//! Staging a firmware bundle: the library half of the `stage` example, which replaced
//! `app/scripts/stage-firmware.ps1` (`docs/V2-DESIGN.md` 5.5).
//!
//! A *build* is a folder with `bootloader.bin`, `partitions.bin`, `firmware.bin` and a
//! `build.json` that says what it is (the CI jobs write it, one folder per board and
//! implementation, uploaded as the artifact `firmware-<id>`; `firmware/scripts/images.sh` writes the
//! same layout):
//!
//! ```json
//! { "board": "esp32-devkit", "version": "0.3.0", "git": "1a2b3c4", "impl": "c", "protocol": 2,
//!   "sizes": { "bootloader.bin": 18320, "partitions.bin": 3072, "firmware.bin": 583328 } }
//! ```
//!
//! [`stage`] checks every build with the board's layout, copies the images to
//! `<to>/<board>/` and writes `<to>/manifest.json` (schema 2). [`check_bundle`] verifies a staged
//! bundle and writes nothing. `src-tauri/build.rs` embeds what the manifest lists.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::FlashError;
use crate::images::FirmwareImages;
use crate::layout::ImageKind;
use crate::manifest::{sha256_hex, FirmwareImpl, Manifest, ManifestBoard, ManifestSegment};

/// `build.json`: what a build folder holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInfo {
    /// Board id (`esp32-devkit`).
    pub board: String,
    /// Firmware version.
    pub version: String,
    /// Short git sha (with `-dirty` for a modified tree).
    pub git: String,
    /// `c` or `rust`.
    #[serde(rename = "impl")]
    pub implementation: FirmwareImpl,
    /// Protocol revision the firmware speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<u32>,
    /// A debug-log build: never bundled.
    #[serde(default)]
    pub debug: bool,
    /// File sizes in bytes, when the build recorded them; a mismatch is an error.
    #[serde(default)]
    pub sizes: BTreeMap<String, u64>,
}

/// A build folder with its `build.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// What the folder holds.
    pub info: BuildInfo,
    /// The folder with the three `.bin` files.
    pub dir: PathBuf,
}

impl Build {
    /// Read `<dir>/build.json`.
    pub fn read(dir: &Path) -> Result<Build, FlashError> {
        let path = dir.join("build.json");
        let bytes = fs::read(&path).map_err(|source| FlashError::ReadFile {
            path: path.clone(),
            source,
        })?;
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let info: BuildInfo = serde_json::from_slice(bytes).map_err(|e| {
            FlashError::Stage(format!("{} is not a build.json: {e}", path.display()))
        })?;
        Ok(Build {
            info,
            dir: dir.to_path_buf(),
        })
    }
}

/// The builds under `from`: `from` itself when it holds a `build.json`, else every folder one
/// level down that does (the layout of `actions/download-artifact` with several artifacts),
/// sorted by name.
pub fn discover_builds(from: &Path) -> Result<Vec<Build>, FlashError> {
    if from.join("build.json").is_file() {
        return Ok(vec![Build::read(from)?]);
    }
    let entries = fs::read_dir(from).map_err(|source| FlashError::ReadFile {
        path: from.to_path_buf(),
        source,
    })?;
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("build.json").is_file())
        .collect();
    dirs.sort();
    if dirs.is_empty() {
        return Err(FlashError::Stage(format!(
            "no build.json in {} or in a folder below it (expected the CI artifacts, for example firmware-esp32-devkit/)",
            from.display()
        )));
    }
    dirs.iter().map(|d| Build::read(d)).collect()
}

/// What [`stage`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageReport {
    /// The manifest that was written.
    pub manifest: Manifest,
    /// Builds that were left out, with the reason.
    pub skipped: Vec<String>,
}

/// Check the builds, copy their images to `<to>/<board>/` and write `<to>/manifest.json`.
///
/// `only` picks one implementation when the builds hold both C and Rust firmware; without it
/// that case is an error, because one bundle holds one implementation. Debug builds are skipped.
/// The staged bundle is verified with [`check_bundle`] before this returns.
pub fn stage(
    builds: &[Build],
    to: &Path,
    only: Option<FirmwareImpl>,
) -> Result<StageReport, FlashError> {
    let err = |msg: String| Err(FlashError::Stage(msg));
    let mut skipped = Vec::new();
    let mut chosen: Vec<&Build> = Vec::new();
    for build in builds {
        if build.info.debug {
            skipped.push(format!(
                "{} (a debug build, never bundled)",
                build.dir.display()
            ));
            continue;
        }
        if !matches!(
            build.info.implementation,
            FirmwareImpl::C | FirmwareImpl::Rust
        ) {
            return err(format!(
                "{}/build.json: impl must be \"c\" or \"rust\"",
                build.dir.display()
            ));
        }
        if only.is_some_and(|want| want != build.info.implementation) {
            skipped.push(format!(
                "{} ({} firmware, not {})",
                build.dir.display(),
                build.info.implementation.label(),
                only.map_or("", FirmwareImpl::label)
            ));
            continue;
        }
        chosen.push(build);
    }
    let Some(first) = chosen.first() else {
        return err(match only {
            Some(want) => format!("no {} build found", want.label()),
            None => "no build to stage".to_owned(),
        });
    };
    let info = &first.info;
    for build in &chosen {
        let b = &build.info;
        if b.implementation != info.implementation {
            return err(format!(
                "builds of both c and rust firmware found ({} and {}): choose one with --impl",
                first.dir.display(),
                build.dir.display()
            ));
        }
        if (b.version.as_str(), b.git.as_str(), b.protocol)
            != (info.version.as_str(), info.git.as_str(), info.protocol)
        {
            return err(format!(
                "{} is {} ({}) but {} is {} ({}): one bundle holds one build",
                build.dir.display(),
                b.version,
                b.git,
                first.dir.display(),
                info.version,
                info.git
            ));
        }
    }

    // Check every build before anything is written.
    let mut prepared: Vec<(&Build, FirmwareImages)> = Vec::new();
    for build in &chosen {
        let id = build.info.board.as_str();
        if let Some((other, _)) = prepared.iter().find(|(b, _)| b.info.board == id) {
            return err(format!(
                "two builds for board {id:?}: {} and {}",
                other.dir.display(),
                build.dir.display()
            ));
        }
        let images = FirmwareImages::from_dir(&build.dir, id)?;
        for kind in ImageKind::ALL {
            if let Some(&size) = build.info.sizes.get(kind.file()) {
                let actual = images.data(kind).len() as u64;
                if size != actual {
                    return err(format!(
                        "{}: build.json says {} is {size} bytes, the file is {actual}",
                        build.dir.display(),
                        kind.file()
                    ));
                }
            }
        }
        prepared.push((build, images));
    }
    prepared.sort_by(|a, b| a.0.info.board.cmp(&b.0.info.board));

    let mut boards = Vec::new();
    for (build, images) in &prepared {
        let id = &build.info.board;
        let folder = to.join(id);
        fs::create_dir_all(&folder)
            .map_err(|e| FlashError::Stage(format!("cannot create {}: {e}", folder.display())))?;
        let mut segments = Vec::new();
        for kind in ImageKind::ALL {
            let data = images.data(kind);
            let target = folder.join(kind.file());
            fs::write(&target, data).map_err(|e| {
                FlashError::Stage(format!("cannot write {}: {e}", target.display()))
            })?;
            segments.push(ManifestSegment {
                file: format!("{id}/{}", kind.file()),
                offset: images.layout().offset(kind),
                sha256: sha256_hex(data),
            });
        }
        boards.push(ManifestBoard {
            id: id.clone(),
            chip: images.layout().chip().to_owned(),
            flash_size: images.layout().board().flash.min_size.to_string(),
            segments,
        });
    }
    let manifest = Manifest {
        schema: crate::manifest::SCHEMA,
        implementation: info.implementation,
        version: info.version.clone(),
        git: info.git.clone(),
        protocol: info.protocol,
        boards,
    };
    manifest.validate()?;
    let path = to.join("manifest.json");
    fs::write(&path, manifest.to_json())
        .map_err(|e| FlashError::Stage(format!("cannot write {}: {e}", path.display())))?;
    check_bundle(to)?;
    Ok(StageReport { manifest, skipped })
}

/// Verify a staged bundle and write nothing: the manifest parses and agrees with the layout of
/// every board it lists, every file is there, matches its hash and passes the image checks.
/// Every board must be one this build of the tool knows.
pub fn check_bundle(dir: &Path) -> Result<Manifest, FlashError> {
    let path = dir.join("manifest.json");
    let json = fs::read(&path).map_err(|source| FlashError::ReadFile { path, source })?;
    let manifest = Manifest::parse(&json)?;
    for board in &manifest.boards {
        FirmwareImages::from_dir(dir, &board.id)?;
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::tests::{good_app, good_bootloader, good_partitions, TempDir};

    fn write_build(dir: &Path, board: &str, imp: &str, version: &str, app: &[u8]) {
        fs::create_dir_all(dir).unwrap();
        let (b, p) = (good_bootloader(), good_partitions());
        fs::write(dir.join("bootloader.bin"), &b).unwrap();
        fs::write(dir.join("partitions.bin"), &p).unwrap();
        fs::write(dir.join("firmware.bin"), app).unwrap();
        let json = format!(
            r#"{{ "board": "{board}", "version": "{version}", "git": "abc1234", "impl": "{imp}", "protocol": 2,
              "sizes": {{ "bootloader.bin": {}, "partitions.bin": {}, "firmware.bin": {} }} }}"#,
            b.len(),
            p.len(),
            app.len()
        );
        fs::write(dir.join("build.json"), json).unwrap();
    }

    fn c_artifact(root: &Path) -> PathBuf {
        let dir = root.join("firmware-esp32-devkit-c");
        write_build(&dir, "esp32-devkit", "c", "0.3.0", &good_app(5000));
        dir
    }

    #[test]
    fn stages_one_board_into_a_schema_2_bundle() {
        let tmp = TempDir::new();
        let from = tmp.0.join("artifacts");
        c_artifact(&from);
        let to = tmp.0.join("bundle");
        let builds = discover_builds(&from).unwrap();
        let report = stage(&builds, &to, None).unwrap();

        let json = fs::read_to_string(to.join("manifest.json")).unwrap();
        assert!(
            json.contains("\"schema\": 2") && json.contains("\"impl\": \"c\""),
            "{json}"
        );
        let m = &report.manifest;
        assert_eq!((m.version.as_str(), m.git.as_str()), ("0.3.0", "abc1234"));
        assert_eq!(m.protocol, Some(2));
        assert_eq!(m.board_ids(), ["esp32-devkit"]);
        let board = m.board("esp32-devkit").unwrap();
        let at: Vec<(&str, u32)> = board
            .segments
            .iter()
            .map(|s| (s.file.as_str(), s.offset))
            .collect();
        assert_eq!(
            at,
            [
                ("esp32-devkit/bootloader.bin", 4096),
                ("esp32-devkit/partitions.bin", 32768),
                ("esp32-devkit/firmware.bin", 65536),
            ]
        );
        assert_eq!(
            (board.chip.as_str(), board.flash_size.as_str()),
            ("esp32", "4MB")
        );
        for seg in &board.segments {
            let bytes = fs::read(to.join(&seg.file)).unwrap();
            assert_eq!(seg.sha256, sha256_hex(&bytes));
        }
        // nothing but the board folder and the manifest
        let mut names: Vec<String> = fs::read_dir(&to)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["esp32-devkit", "manifest.json"]);

        // the bundle checks, flashes (plan) and is idempotent
        assert_eq!(check_bundle(&to).unwrap(), *m);
        let again = stage(&builds, &to, None).unwrap();
        assert_eq!(again.manifest, *m);
    }

    #[test]
    fn a_build_folder_can_be_given_directly() {
        let tmp = TempDir::new();
        let dir = c_artifact(&tmp.0);
        let builds = discover_builds(&dir).unwrap();
        assert_eq!(builds.len(), 1);
        assert_eq!(builds[0].dir, dir);
    }

    #[test]
    fn check_detects_a_changed_file_a_missing_file_and_a_foreign_manifest() {
        let tmp = TempDir::new();
        let from = tmp.0.join("a");
        c_artifact(&from);
        let to = tmp.0.join("b");
        stage(&discover_builds(&from).unwrap(), &to, None).unwrap();

        let app = to.join("esp32-devkit").join("firmware.bin");
        let original = fs::read(&app).unwrap();
        let mut changed = original.clone();
        changed[100] ^= 1;
        fs::write(&app, &changed).unwrap();
        assert_eq!(check_bundle(&to).unwrap_err().kind(), "bad-image");
        fs::remove_file(&app).unwrap();
        assert_eq!(check_bundle(&to).unwrap_err().kind(), "read-file");
        fs::write(&app, &original).unwrap();
        check_bundle(&to).unwrap();

        let manifest = to.join("manifest.json");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(
            &manifest,
            text.replace("\"offset\": 65536", "\"offset\": 36864"),
        )
        .unwrap();
        let err = check_bundle(&to).unwrap_err();
        assert_eq!(err.kind(), "manifest");
        assert!(err.to_string().contains("would write nvs"), "{err}");
        assert_eq!(
            check_bundle(&tmp.0.join("missing")).unwrap_err().kind(),
            "read-file"
        );
    }

    #[test]
    fn debug_builds_are_skipped_and_both_implementations_need_a_choice() {
        let tmp = TempDir::new();
        let c = tmp.0.join("firmware-esp32-devkit-c");
        write_build(&c, "esp32-devkit", "c", "0.3.0", &good_app(5000));
        let rust = tmp.0.join("firmware-esp32-devkit");
        write_build(&rust, "esp32-devkit", "rust", "0.4.0", &good_app(6000));
        let debug = tmp.0.join("firmware-esp32-devkit-debug-log");
        write_build(&debug, "esp32-devkit", "rust", "0.4.0", &good_app(7000));
        let text = fs::read_to_string(debug.join("build.json")).unwrap();
        fs::write(
            debug.join("build.json"),
            text.replacen('{', "{ \"debug\": true,", 1),
        )
        .unwrap();

        let builds = discover_builds(&tmp.0).unwrap();
        assert_eq!(builds.len(), 3);
        let to = tmp.0.join("out");
        let err = stage(&builds, &to, None).unwrap_err();
        assert!(err.to_string().contains("choose one with --impl"), "{err}");
        assert!(!to.exists(), "nothing is written on an error");

        let report = stage(&builds, &to, Some(FirmwareImpl::Rust)).unwrap();
        assert_eq!(report.manifest.version, "0.4.0");
        assert_eq!(report.manifest.implementation, FirmwareImpl::Rust);
        assert_eq!(report.skipped.len(), 2, "{:?}", report.skipped);
        assert_eq!(
            fs::metadata(to.join("esp32-devkit").join("firmware.bin"))
                .unwrap()
                .len(),
            6000
        );

        let c_only = stage(&builds, &tmp.0.join("out-c"), Some(FirmwareImpl::C)).unwrap();
        assert_eq!(c_only.manifest.implementation, FirmwareImpl::C);
    }

    #[test]
    fn refuses_unknown_boards_duplicates_disagreeing_versions_and_wrong_sizes() {
        let tmp = TempDir::new();
        let a = tmp.0.join("a");
        write_build(&a, "esp32-devkit", "c", "0.3.0", &good_app(5000));

        let unknown = tmp.0.join("unknown");
        write_build(&unknown, "future-board", "c", "0.3.0", &good_app(5000));
        let err = stage(&[Build::read(&unknown).unwrap()], &tmp.0.join("o1"), None).unwrap_err();
        assert_eq!(err.kind(), "unknown-board");

        let dup = tmp.0.join("dup");
        write_build(&dup, "esp32-devkit", "c", "0.3.0", &good_app(5000));
        let builds = [Build::read(&a).unwrap(), Build::read(&dup).unwrap()];
        let err = stage(&builds, &tmp.0.join("o2"), None).unwrap_err();
        assert!(err.to_string().contains("two builds for board"), "{err}");

        let newer = tmp.0.join("newer");
        write_build(&newer, "esp32-devkit", "c", "0.3.1", &good_app(5000));
        let builds = [Build::read(&a).unwrap(), Build::read(&newer).unwrap()];
        let err = stage(&builds, &tmp.0.join("o3"), None).unwrap_err();
        assert!(
            err.to_string().contains("one bundle holds one build"),
            "{err}"
        );

        let sized = tmp.0.join("sized");
        write_build(&sized, "esp32-devkit", "c", "0.3.0", &good_app(5000));
        fs::write(sized.join("firmware.bin"), good_app(5004)).unwrap();
        let err = stage(&[Build::read(&sized).unwrap()], &tmp.0.join("o4"), None).unwrap_err();
        assert!(
            err.to_string()
                .contains("build.json says firmware.bin is 5000"),
            "{err}"
        );

        assert!(stage(&[], &tmp.0.join("o5"), None).is_err());
        assert!(discover_builds(&tmp.0.join("nothing-here")).is_err());
    }

    #[test]
    fn an_image_the_board_cannot_hold_is_refused_when_staging() {
        let tmp = TempDir::new();
        let dir = tmp.0.join("big");
        write_build(&dir, "esp32-devkit", "c", "0.3.0", &good_app(0x18_0001));
        let err = stage(&[Build::read(&dir).unwrap()], &tmp.0.join("o"), None).unwrap_err();
        assert_eq!(err.kind(), "bad-image");
        assert!(!tmp.0.join("o").exists());
    }

    #[test]
    fn build_json_must_name_c_or_rust() {
        let tmp = TempDir::new();
        let dir = tmp.0.join("x");
        write_build(&dir, "esp32-devkit", "zig", "0.3.0", &good_app(5000));
        let err = stage(&[Build::read(&dir).unwrap()], &tmp.0.join("o"), None).unwrap_err();
        assert!(err.to_string().contains("impl must be"), "{err}");
        fs::write(dir.join("build.json"), "not json").unwrap();
        assert!(Build::read(&dir).is_err());
    }
}
