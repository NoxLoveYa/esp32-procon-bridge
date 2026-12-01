//! Stages the firmware bundle the app embeds (`app/src-tauri/build.rs`) and the release zip.
//! Replaces `app/scripts/stage-firmware.ps1`; the logic is `firmware_flash::stage`.
//!
//! ```text
//! stage --from <artifacts> [--to src-tauri/firmware] [--impl rust|c]
//! stage --to src-tauri/firmware --check
//! ```
//!
//! `--from` takes the folder of CI artifacts (`firmware-<id>/` folders, each with the three
//! `.bin` files and a `build.json`; `firmware/scripts/images.sh` writes the same layout to
//! `firmware/out/<board>`) or one such folder. It writes `<to>/<board>/*.bin` and
//! `<to>/manifest.json` (schema 2) and verifies the result. `--impl` picks the implementation to
//! bundle: `rust` unless told otherwise (`c` only stages an old C build). Debug-log builds are
//! never bundled. `--check` verifies an existing bundle and writes nothing: it prints
//! `bundle ok: N board(s)` and exits 0, or says what is wrong and exits 1.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use firmware_flash::stage;
use firmware_flash::{FirmwareImpl, Manifest};

const USAGE: &str =
    "usage: stage --from <artifacts> [--to <dir>] [--impl rust|c]\n       stage --to <dir> --check";

struct Args {
    from: Option<PathBuf>,
    to: PathBuf,
    only: FirmwareImpl,
    check: bool,
}

/// `app/src-tauri/firmware`, found from this crate's own folder.
fn default_to() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/firmware")
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        from: None,
        to: default_to(),
        only: FirmwareImpl::Rust,
        check: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--from" => args.from = Some(PathBuf::from(value("--from")?)),
            "--to" => args.to = PathBuf::from(value("--to")?),
            "--impl" => {
                let text = value("--impl")?;
                args.only = FirmwareImpl::parse(&text)
                    .ok_or(format!("--impl is rust or c, not {text:?}"))?;
            }
            "--check" => args.check = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    match (args.check, args.from.is_some()) {
        (true, false) | (false, true) => Ok(args),
        (true, true) => Err("--check reads --to only: leave --from out".into()),
        (false, false) => Err("give --from or --check".into()),
    }
}

fn describe(manifest: &Manifest) {
    for board in &manifest.boards {
        println!(
            "  {}  ({}, {} flash)",
            board.id, board.chip, board.flash_size
        );
        for seg in &board.segments {
            println!("    {:<30} {:#07x}  {}", seg.file, seg.offset, seg.sha256);
        }
    }
}

fn boards_text(manifest: &Manifest) -> String {
    let n = manifest.boards.len();
    format!("{n} board{}", if n == 1 { "" } else { "s" })
}

fn run(args: &Args) -> Result<(), String> {
    if args.check {
        let manifest = stage::check_bundle(&args.to).map_err(|e| e.to_string())?;
        println!("bundle ok: {}", boards_text(&manifest));
        println!(
            "  firmware {} ({}, {}) in {}",
            manifest.version,
            manifest.git,
            manifest.implementation.label(),
            args.to.display()
        );
        describe(&manifest);
        return Ok(());
    }
    let Some(from) = &args.from else {
        return Err("nothing to stage".into());
    };
    let builds = stage::discover_builds(from).map_err(|e| e.to_string())?;
    let report = stage::stage(&builds, &args.to, Some(args.only)).map_err(|e| e.to_string())?;
    let m = &report.manifest;
    println!(
        "Staged firmware {} ({}, {}) into {}",
        m.version,
        m.git,
        m.implementation.label(),
        args.to.display()
    );
    describe(m);
    for note in &report.skipped {
        println!("  skipped {note}");
    }
    println!("Wrote {}", args.to.join("manifest.json").display());
    println!("bundle ok: {}", boards_text(m));
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(msg) => {
            if !msg.is_empty() {
                eprintln!("error: {msg}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("stage: {msg}");
            ExitCode::FAILURE
        }
    }
}
