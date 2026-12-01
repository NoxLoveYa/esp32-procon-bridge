//! Compiles the pure C modules of the C firmware for the differential tests, only with the feature
//! `c-parity` (docs/V2-DESIGN.md 3.12.2). Without the feature this script does nothing, so a normal
//! build needs no C compiler.

#[cfg(feature = "c-parity")]
fn main() {
    use std::path::PathBuf;

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    // app/crates/procon-fw-core -> repository root
    let root = manifest.join("../../..");
    let src = root.join("firmware").join("src");
    let probe = manifest.join("tests").join("c_parity").join("probe.c");

    // The pure modules of `firmware/platformio.ini` [env:native]. `pace.c` belongs to WP10: it is
    // compiled here so that package only adds its bindings.
    let modules = [
        "crc8.c",
        "frame_parser.c",
        "spi_image.c",
        "pro_report.c",
        "rt_config.c",
        "pace.c",
        "bridge_stats.c",
        "link_watch.c",
        "info.c",
    ];

    let mut build = cc::Build::new();
    build
        .include(&src)
        .warnings(true)
        .flag_if_supported("-Wno-unused-function")
        .file(&probe);
    println!("cargo:rerun-if-changed={}", probe.display());
    for module in modules {
        let file = src.join(module);
        println!("cargo:rerun-if-changed={}", file.display());
        build.file(file);
    }
    for header in [
        "config.h",
        "protocol.h",
        "pro_report.h",
        "spi_image.h",
        "rt_config.h",
        "pace.h",
        "bridge_stats.h",
        "link_watch.h",
        "frame_parser.h",
        "crc8.h",
        "info.h",
    ] {
        println!("cargo:rerun-if-changed={}", src.join(header).display());
    }
    build.compile("procon_c_parity");
    println!("cargo:rerun-if-changed=build.rs");
}

#[cfg(not(feature = "c-parity"))]
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
