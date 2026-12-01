use std::fmt::Write as _;
use std::path::PathBuf;

/// The firmware images that `scripts/stage-firmware.ps1` puts in `src-tauri/firmware/` are embedded in the exe
/// (`include_bytes!`), so the installer and the portable zip carry the firmware they were built with.
///
/// All four files must be there. Without them the build still works and the app offers "Flash from file" only
/// (`firmware_bundle::bundled_images` says so): a developer build needs no staged firmware. Only a release build
/// warns, because shipping it that way is almost never meant.
const FILES: [&str; 4] = [
    "manifest.json",
    "bootloader.bin",
    "partitions.bin",
    "firmware.bin",
];

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let dir = manifest_dir.join("firmware");

    // A file that does not exist yet makes cargo rerun this script on every build, which is cheap and
    // is what picks up a staging done after the first build.
    println!("cargo:rerun-if-changed={}", dir.display());
    for name in FILES {
        println!("cargo:rerun-if-changed={}", dir.join(name).display());
    }

    let all_there = FILES.iter().all(|n| dir.join(n).is_file());
    let mut code = String::from("// Written by build.rs.\n");
    if all_there {
        let path = |n: &str| format!("{:?}", dir.join(n).to_string_lossy());
        writeln!(
            code,
            "static BUNDLED: Option<Files> = Some(Files {{\n    manifest: include_bytes!({}),\n    bootloader: include_bytes!({}),\n    partitions: include_bytes!({}),\n    app: include_bytes!({}),\n}});",
            path("manifest.json"),
            path("bootloader.bin"),
            path("partitions.bin"),
            path("firmware.bin"),
        )
        .unwrap();
    } else {
        code.push_str("static BUNDLED: Option<Files> = None;\n");
        if std::env::var("PROFILE").as_deref() == Ok("release") {
            println!(
                "cargo:warning=no firmware staged in src-tauri/firmware: this build cannot flash the bundled firmware (run scripts/stage-firmware.ps1 first)"
            );
        }
    }
    std::fs::write(out.join("bundled_firmware.rs"), code).expect("write bundled_firmware.rs");

    tauri_build::build();
}
