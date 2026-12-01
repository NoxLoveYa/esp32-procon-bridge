//! Firmware for the flash commands: the bundle embedded by `build.rs` (staged by
//! `cargo run -p firmware-flash --example stage`: `manifest.json` and one folder of images per board), images
//! picked from disk, and the [`FlashRunner`] that hands a job to `firmware-flash`.
//!
//! Every image is checked here, when the job is built, so a bad file fails before the supervisor stops the bridge
//! and lets go of the COM port. Every image set is for one board: the `*_for` functions take the id the app chose
//! (override, firmware INFO, chip detection: `commands::board_for_flash`).

use std::path::Path;

use bridge_core::state::{FlashProgress, FlashStage};
use bridge_core::FlashRunner;
use firmware_flash::{BundleSummary, EspFlasher, FirmwareImages, FlashPort, Manifest, Stage};

/// The staged bundle, embedded in the exe: `manifest.json` and the files it lists, by their path in the manifest
/// (`esp32-devkit/firmware.bin`).
pub struct Bundle {
    pub manifest: &'static [u8],
    pub files: &'static [(&'static str, &'static [u8])],
}

impl Bundle {
    /// The bytes of one file of the manifest.
    fn file(&self, path: &str) -> Option<&'static [u8]> {
        self.files
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| *bytes)
    }
}

// `static BUNDLED: Option<Bundle>`: `Some` when `src-tauri/firmware/manifest.json` (schema 2) and every file it lists
// were there at build time.
include!(concat!(env!("OUT_DIR"), "/bundled_firmware.rs"));

const NOT_STAGED: &str =
    "This build has no bundled firmware (it was built without images in src-tauri/firmware). \
Use \"Flash from file\", or stage the images with `cargo run -p firmware-flash --example stage` and rebuild.";

/// The embedded bundle's manifest, for `firmware_info`. `None` when none is embedded (or the manifest is broken,
/// which `bundled_images` then reports).
pub fn bundled_manifest() -> Option<BundleSummary> {
    bundled_full_manifest().map(|m| m.summary())
}

/// The embedded bundle's manifest as it is: boards, implementation, protocol.
pub fn bundled_full_manifest() -> Option<Manifest> {
    BUNDLED
        .as_ref()
        .and_then(|b| Manifest::parse(b.manifest).ok())
}

/// The embedded images of one board, checked against the manifest's sha256 and the board's layout.
pub fn bundled_images_for(board: &str) -> Result<FirmwareImages, String> {
    let Some(bundle) = BUNDLED.as_ref() else {
        return Err(NOT_STAGED.to_string());
    };
    FirmwareImages::from_bundled(bundle.manifest, board, &|path| bundle.file(path))
        .map_err(|e| e.to_string())
}

/// The names a firmware build folder holds: picking any of them in the file dialog means that folder.
fn is_build_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|n| {
            matches!(
                n.as_str(),
                "bootloader.bin" | "partitions.bin" | "firmware.bin" | "manifest.json"
            )
        })
}

/// Images of one board from a path the user picked: a folder (a staged bundle, a build folder), a file of such a
/// folder (the folder is used), or one merged image written at 0x0.
pub fn images_from_path_for(path: &Path, board: &str) -> Result<FirmwareImages, String> {
    if path.is_file() && is_build_file(path) {
        if let Some(dir) = path.parent() {
            return match FirmwareImages::from_dir(dir, board) {
                Ok(images) => Ok(images),
                // `firmware.bin` can also be the name of a merged image.
                Err(dir_error) => {
                    FirmwareImages::from_path(path, board).map_err(|_| dir_error.to_string())
                }
            };
        }
    }
    FirmwareImages::from_path(path, board).map_err(|e| e.to_string())
}

/// The job for the supervisor: the plan is built (and every check run) now.
pub fn make_job(
    images: &FirmwareImages,
    erase_nvs: bool,
    what: &str,
) -> Result<bridge_core::FlashJob, String> {
    let job = firmware_flash::FlashJob::new(images, erase_nvs).map_err(|e| e.to_string())?;
    let version = images
        .version()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    let erase = if erase_nvs {
        ", erasing pairing and settings"
    } else {
        ""
    };
    Ok(bridge_core::FlashJob::new(
        job,
        format!("{what}{version}{erase}"),
    ))
}
fn stage(s: Stage) -> FlashStage {
    match s {
        Stage::Connecting => FlashStage::Connecting,
        Stage::Erasing => FlashStage::Erasing,
        Stage::Writing => FlashStage::Writing,
        Stage::Verifying => FlashStage::Verifying,
        Stage::Resetting => FlashStage::Resetting,
        Stage::Done => FlashStage::Done,
        Stage::Error => FlashStage::Error,
    }
}

fn progress(p: firmware_flash::FlashProgress) -> FlashProgress {
    FlashProgress {
        stage: stage(p.stage),
        segment: p.segment,
        done: p.done,
        total: p.total,
        message: p.message,
    }
}

/// Runs a job on the `flash-worker` thread: the payload is the `firmware_flash::FlashJob` built by [`make_job`].
pub struct EspRunner;

impl FlashRunner for EspRunner {
    fn flash(
        &self,
        port: &str,
        job: &bridge_core::FlashJob,
        report: &mut dyn FnMut(FlashProgress),
    ) -> Result<(), String> {
        let Some(payload) = job.payload.downcast_ref::<firmware_flash::FlashJob>() else {
            return Err("internal error: the flash job is not a firmware-flash job".to_string());
        };
        EspFlasher::new()
            .flash(&FlashPort::new(port), payload, &mut |p| {
                // The supervisor reports the failure itself, with the error text: one error event, not two.
                if p.stage != Stage::Error {
                    report(progress(p));
                }
            })
            .map_err(|e| e.to_string())
    }

    fn detect(&self, port: &str) -> Result<firmware_flash::DeviceFacts, String> {
        EspFlasher::new()
            .detect(&FlashPort::new(port))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use firmware_flash::DEFAULT_BOARD;

    #[test]
    fn stages_map_one_to_one() {
        for (from, to) in [
            (Stage::Connecting, FlashStage::Connecting),
            (Stage::Erasing, FlashStage::Erasing),
            (Stage::Writing, FlashStage::Writing),
            (Stage::Verifying, FlashStage::Verifying),
            (Stage::Resetting, FlashStage::Resetting),
            (Stage::Done, FlashStage::Done),
            (Stage::Error, FlashStage::Error),
        ] {
            assert_eq!(stage(from), to);
        }
        let mapped = progress(firmware_flash::FlashProgress {
            stage: Stage::Writing,
            segment: Some("firmware.bin".into()),
            done: 10,
            total: 40,
            message: Some("x".into()),
        });
        assert_eq!(
            (
                mapped.stage,
                mapped.segment.as_deref(),
                mapped.done,
                mapped.total,
                mapped.message.as_deref()
            ),
            (FlashStage::Writing, Some("firmware.bin"), 10, 40, Some("x"))
        );
    }

    #[test]
    fn staged_images_pass_their_own_checksums() {
        // Both outcomes are right: a developer build without staged images says so, a staged one verifies.
        match (BUNDLED.is_some(), bundled_images_for(DEFAULT_BOARD)) {
            (true, Ok(images)) => {
                let manifest = bundled_manifest().expect("a staged manifest parses");
                assert_eq!(images.version(), Some(manifest.version.as_str()));
                assert_eq!(images.board_id(), "esp32-devkit");
                let full = bundled_full_manifest().expect("a staged manifest parses");
                assert!(full.board("esp32-devkit").is_some());
                assert!(make_job(&images, false, "bundled").is_ok());
            }
            (false, Err(e)) => {
                assert!(e.contains("Flash from file"), "{e}");
                assert!(bundled_full_manifest().is_none());
            }
            (staged, result) => panic!(
                "staged = {staged} but bundled_images() = {:?}",
                result.map(|_| ())
            ),
        }
    }

    #[test]
    fn a_board_the_bundle_does_not_know_is_a_sentence() {
        let Some(e) = bundled_images_for("future-board").err() else {
            panic!("an unknown board must not give images");
        };
        // Without a bundle the answer is the "not staged" text, with one it names the board.
        assert!(
            e.contains("Flash from file") || e.contains("future-board"),
            "{e}"
        );
    }

    #[test]
    fn a_missing_file_or_folder_is_a_sentence_not_a_panic() {
        let e = images_from_path_for(
            Path::new("C:\\does\\not\\exist\\firmware.bin"),
            DEFAULT_BOARD,
        )
        .unwrap_err();
        assert!(e.contains("firmware.bin"), "{e}");
    }

    #[test]
    fn the_runner_refuses_a_job_that_is_not_ours_without_touching_a_port() {
        let job = bridge_core::FlashJob::new(42_u32, "something else");
        let mut events = 0;
        let err = EspRunner
            .flash("COM-none", &job, &mut |_| events += 1)
            .unwrap_err();
        assert!(err.contains("not a firmware-flash job"), "{err}");
        assert_eq!(events, 0);
    }

    #[test]
    fn detection_stops_at_a_port_that_does_not_exist_with_a_sentence_and_opens_nothing() {
        // `usb_port_info` only enumerates the ports: a name that is not in the list fails before any port is opened.
        let err = EspRunner.detect("COM-does-not-exist").unwrap_err();
        assert!(err.contains("not a USB serial port"), "{err}");
    }

    #[test]
    fn the_runner_stops_at_a_port_that_does_not_exist_and_reports_one_error() {
        // `usb_port_info` only enumerates the ports: a name that is not in the list fails before any port is opened.
        let Ok(images) = bundled_images_for(DEFAULT_BOARD) else {
            return;
        };
        let job = make_job(&images, false, "bundled").unwrap();
        let mut stages = Vec::new();
        let err = EspRunner
            .flash("COM-does-not-exist", &job, &mut |p| stages.push(p.stage))
            .unwrap_err();
        assert!(err.contains("not a USB serial port"), "{err}");
        assert_eq!(
            stages,
            [FlashStage::Connecting],
            "the error is the supervisor's to report"
        );
    }
}
