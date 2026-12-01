//! Firmware for the flash commands: the images embedded by `build.rs` (staged by `scripts/stage-firmware.ps1`),
//! images picked from disk, and the [`FlashRunner`] that hands a job to `firmware-flash`.
//!
//! Every image is checked here, when the job is built, so a bad file fails before the supervisor stops the bridge
//! and lets go of the COM port.

use std::path::Path;

use bridge_core::state::{FlashProgress, FlashStage};
use bridge_core::FlashRunner;
use firmware_flash::{EspFlasher, FirmwareImages, FlashPort, Manifest, Stage};

/// The staged files, embedded in the exe.
pub struct Files {
    pub manifest: &'static [u8],
    pub bootloader: &'static [u8],
    pub partitions: &'static [u8],
    pub app: &'static [u8],
}

// `static BUNDLED: Option<Files>`: `Some` when all four files were in `src-tauri/firmware/` at build time.
include!(concat!(env!("OUT_DIR"), "/bundled_firmware.rs"));

const NOT_STAGED: &str =
    "This build has no bundled firmware (it was built without images in src-tauri/firmware). \
Use \"Flash from file\", or stage the images with scripts/stage-firmware.ps1 and rebuild.";

/// The manifest of the embedded images, for `firmware_info`. `None` when none are embedded (or the manifest is
/// broken, which `bundled_images` then reports).
pub fn bundled_manifest() -> Option<Manifest> {
    BUNDLED
        .as_ref()
        .and_then(|f| Manifest::parse(f.manifest).ok())
}

/// The embedded images, checked against the manifest's sha256.
pub fn bundled_images() -> Result<FirmwareImages, String> {
    let Some(f) = BUNDLED.as_ref() else {
        return Err(NOT_STAGED.to_string());
    };
    FirmwareImages::from_bundled(f.manifest, f.bootloader, f.partitions, f.app)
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

/// Images from a path the user picked: a folder, a file of a build folder (the folder is used), or one merged
/// image written at 0x0.
pub fn images_from_path(path: &Path) -> Result<FirmwareImages, String> {
    if path.is_file() && is_build_file(path) {
        if let Some(dir) = path.parent() {
            return match FirmwareImages::from_dir(dir) {
                Ok(images) => Ok(images),
                // `firmware.bin` can also be the name of a merged image.
                Err(dir_error) => {
                    FirmwareImages::from_path(path).map_err(|_| dir_error.to_string())
                }
            };
        }
    }
    FirmwareImages::from_path(path).map_err(|e| e.to_string())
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        match (BUNDLED.is_some(), bundled_images()) {
            (true, Ok(images)) => {
                let manifest = bundled_manifest().expect("a staged manifest parses");
                assert_eq!(images.version(), Some(manifest.version.as_str()));
                assert!(make_job(&images, false, "bundled").is_ok());
            }
            (false, Err(e)) => assert!(e.contains("Flash from file"), "{e}"),
            (staged, result) => panic!(
                "staged = {staged} but bundled_images() = {:?}",
                result.map(|_| ())
            ),
        }
    }

    #[test]
    fn a_missing_file_or_folder_is_a_sentence_not_a_panic() {
        let e = images_from_path(Path::new("C:\\does\\not\\exist\\firmware.bin")).unwrap_err();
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
    fn the_runner_stops_at_a_port_that_does_not_exist_and_reports_one_error() {
        // `usb_port_info` only enumerates the ports: a name that is not in the list fails before any port is opened.
        let Ok(images) = bundled_images() else { return };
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
