//! Stages the firmware bundle the app embeds (`app/src-tauri/build.rs`) and the release zip.
//! Replaces `app/scripts/stage-firmware.ps1`; the logic is `firmware_flash::stage`.
//!
//! ```text
//! stage --from <artifacts> [--to src-tauri/firmware] [--impl c|rust]
//! stage --pio ..\firmware\.pio\build\esp32dev [--board esp32-devkit] [--to src-tauri/firmware]
//! stage --to src-tauri/firmware --check
//! ```
//!
//! `--from` takes the folder of CI artifacts (`firmware-<id>[-c]/` folders, each with the three
//! `.bin` files and a `build.json`) or one such folder. It writes `<to>/<board>/*.bin` and
//! `<to>/manifest.json` (schema 2) and verifies the result. `--impl` picks C or Rust firmware
//! when the artifacts hold both; debug-log builds are never bundled.
//!
//! `--pio` is the local shortcut: a PlatformIO build folder, with the version read from
//! `firmware/src/main.c` and the git sha from `git`. `--check` verifies an existing bundle and
//! writes nothing: it prints `bundle ok: N board(s)` and exits 0, or says what is wrong and
//! exits 1.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use firmware_flash::stage::{self, Build, BuildInfo};
use firmware_flash::{FirmwareImpl, Manifest, DEFAULT_BOARD};

const USAGE: &str = "usage: stage --from <artifacts> [--to <dir>] [--impl c|rust]\n       stage --pio <build folder> [--board <id>] [--to <dir>]\n       stage --to <dir> --check";

struct Args {
    from: Option<PathBuf>,
    pio: Option<PathBuf>,
    to: PathBuf,
    board: String,
    only: Option<FirmwareImpl>,
    check: bool,
}

/// `app/src-tauri/firmware`, found from this crate's own folder.
fn default_to() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/firmware")
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        from: None,
        pio: None,
        to: default_to(),
        board: DEFAULT_BOARD.to_string(),
        only: None,
        check: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--from" => args.from = Some(PathBuf::from(value("--from")?)),
            "--pio" => args.pio = Some(PathBuf::from(value("--pio")?)),
            "--to" => args.to = PathBuf::from(value("--to")?),
            "--board" => args.board = value("--board")?,
            "--impl" => {
                let text = value("--impl")?;
                args.only = Some(
                    FirmwareImpl::parse(&text)
                        .ok_or(format!("--impl is c or rust, not {text:?}"))?,
                );
            }
            "--check" => args.check = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    match (args.check, args.from.is_some(), args.pio.is_some()) {
        (true, false, false) | (false, true, false) | (false, false, true) => Ok(args),
        (true, _, _) => Err("--check reads --to only: leave --from and --pio out".into()),
        (false, false, false) => Err("give --from, --pio or --check".into()),
        (false, true, true) => Err("give --from or --pio, not both".into()),
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// `#define FW_VERSION "0.3.0"` of the C firmware.
fn c_firmware_version() -> Result<String, String> {
    let path = repo_root().join("firmware/src/main.c");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("#define FW_VERSION"))
        .find_map(|rest| rest.trim().strip_prefix('"')?.split('"').next())
        .map(str::to_owned)
        .ok_or_else(|| format!("FW_VERSION not found in {}", path.display()))
}

/// Short git sha of HEAD, `-dirty` when the firmware folder has changes. `unknown` without git.
fn git_short_sha() -> String {
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(repo_root())
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    let Some(sha) = git(&["rev-parse", "--short", "HEAD"]).filter(|s| !s.is_empty()) else {
        return "unknown".to_owned();
    };
    let dirty = git(&["status", "--porcelain", "--", "firmware"]).is_some_and(|s| !s.is_empty());
    if dirty {
        format!("{sha}-dirty")
    } else {
        sha
    }
}

/// The C firmware speaks protocol revision 2 from 0.3.0 on (INFO).
fn protocol_of(version: &str) -> Option<u32> {
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let (major, minor) = (parts.next()??, parts.next()??);
    Some(if (major, minor) >= (0, 3) { 2 } else { 1 })
}

fn build_from_pio(args: &Args, dir: &Path) -> Result<Build, String> {
    let version = c_firmware_version()?;
    Ok(Build {
        info: BuildInfo {
            board: args.board.clone(),
            protocol: protocol_of(&version),
            version,
            git: git_short_sha(),
            implementation: FirmwareImpl::C,
            debug: false,
            sizes: Default::default(),
        },
        dir: dir.to_path_buf(),
    })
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
    let builds = match (&args.from, &args.pio) {
        (Some(from), _) => stage::discover_builds(from).map_err(|e| e.to_string())?,
        (None, Some(pio)) => vec![build_from_pio(args, pio)?],
        (None, None) => return Err("nothing to stage".into()),
    };
    let report = stage::stage(&builds, &args.to, args.only).map_err(|e| e.to_string())?;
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
