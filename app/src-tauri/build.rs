use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

/// The firmware bundle that `cargo run -p firmware-flash --example stage` puts in `src-tauri/firmware/` is embedded
/// in the exe (`include_bytes!`), so the installer and the portable zip carry the firmware they were built with.
///
/// `firmware/manifest.json` (schema 2) lists the images: one `include_bytes!` is generated for every segment of every
/// board. This script only reads the list. What the images must be (offsets, hashes, layout of each board) is checked
/// at run time by `firmware-flash`, which also reads the same manifest.
///
/// Without a usable bundle the build still works and the app offers "Flash from file" only
/// (`firmware_bundle::bundled_images` says so): a developer build needs no staged firmware. A bundle that exists but
/// cannot be used (an old schema 1 staging, a missing file) is left out with a warning. Only a release build warns
/// about a missing bundle, because shipping it that way is almost never meant.
const STAGE: &str = "cargo run -p firmware-flash --example stage";

/// What a usable bundle is made of: the manifest and every file it lists, relative to `src-tauri/firmware`.
struct Bundle {
    files: Vec<String>,
}

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let dir = manifest_dir.join("firmware");

    // A file that does not exist yet makes cargo rerun this script on every build, which is cheap and
    // is what picks up a staging done after the first build.
    println!("cargo:rerun-if-changed={}", dir.display());
    println!(
        "cargo:rerun-if-changed={}",
        dir.join("manifest.json").display()
    );

    let manifest = dir.join("manifest.json");
    let mut code = String::from("// Written by build.rs.\n");
    match read_bundle(&manifest) {
        Ok(Some(bundle)) => match bundle.files.iter().find(|f| !dir.join(f).is_file()) {
            None => {
                for file in &bundle.files {
                    println!("cargo:rerun-if-changed={}", dir.join(file).display());
                }
                let path = |n: &str| format!("{:?}", dir.join(n).to_string_lossy());
                writeln!(
                    code,
                    "static BUNDLED: Option<Bundle> = Some(Bundle {{\n    manifest: include_bytes!({}),\n    files: &[",
                    path("manifest.json")
                )
                .unwrap();
                for file in &bundle.files {
                    writeln!(code, "        ({file:?}, include_bytes!({})),", path(file)).unwrap();
                }
                code.push_str("    ],\n});\n");
            }
            Some(missing) => {
                println!(
                    "cargo:warning=src-tauri/firmware/manifest.json lists {missing}, which is not there: no firmware is bundled (run {STAGE})"
                );
                code.push_str("static BUNDLED: Option<Bundle> = None;\n");
            }
        },
        Ok(None) => {
            code.push_str("static BUNDLED: Option<Bundle> = None;\n");
            if std::env::var("PROFILE").as_deref() == Ok("release") {
                println!(
                    "cargo:warning=no firmware staged in src-tauri/firmware: this build cannot flash the bundled firmware (run {STAGE})"
                );
            }
        }
        Err(why) => {
            println!(
                "cargo:warning=src-tauri/firmware/manifest.json is not usable ({why}): no firmware is bundled (run {STAGE})"
            );
            code.push_str("static BUNDLED: Option<Bundle> = None;\n");
        }
    }
    std::fs::write(out.join("bundled_firmware.rs"), code).expect("write bundled_firmware.rs");

    tauri_build::build();
}

/// `Ok(None)` when there is no manifest; the listed files of a schema 2 manifest otherwise.
fn read_bundle(manifest: &Path) -> Result<Option<Bundle>, String> {
    let bytes = match std::fs::read(manifest) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let json: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    match json.get("schema").and_then(serde_json::Value::as_u64) {
        Some(2) => {}
        Some(n) => return Err(format!("schema {n}, this build reads schema 2")),
        None => return Err("schema 1: stage again".to_string()),
    }
    let boards = json
        .get("boards")
        .and_then(serde_json::Value::as_array)
        .ok_or("no boards list")?;
    let mut files = vec![];
    for board in boards {
        let segments = board
            .get("segments")
            .and_then(serde_json::Value::as_array)
            .ok_or("a board without segments")?;
        for segment in segments {
            let file = segment
                .get("file")
                .and_then(serde_json::Value::as_str)
                .ok_or("a segment without a file")?;
            if !is_plain_relative_path(file) {
                return Err(format!("{file:?} is not a path inside the firmware folder"));
            }
            files.push(file.to_string());
        }
    }
    if files.is_empty() {
        return Err("no segments".to_string());
    }
    Ok(Some(Bundle { files }))
}

/// Only names below the firmware folder: no `..`, no root, no drive.
fn is_plain_relative_path(file: &str) -> bool {
    !file.is_empty()
        && !file.contains('\\')
        && Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}
