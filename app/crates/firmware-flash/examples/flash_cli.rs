//! Command-line front end of the flash job.
//!
//! ```text
//! flash_cli --port COM5 --dir ..\src-tauri\firmware [--board esp32-devkit] [--erase-nvs]
//! flash_cli --port COM5 --file merged.bin
//! flash_cli --port COM5 --dir <folder> --board auto       # read the chip, pick the board
//! flash_cli --port COM5 --detect                          # read the chip, print the verdict
//! flash_cli --dry-run --board esp32-devkit --dir <folder> # plan only, no port is opened
//! ```
//!
//! `--dir` takes a staged bundle (`manifest.json` and one folder per board, written by the
//! `stage` example), a build folder (`firmware/.pio/build/esp32dev`, a CI artifact) or a folder
//! with a `<board>/` build folder; `--file` takes one merged image. `--board` names the board of
//! the images (default `esp32-devkit`); `auto` reads the chip first and picks the board that
//! fits. A normal flash keeps the pairing; `--erase-nvs` forgets the pairing and the settings.
//! The job refuses, before any write, a chip the board cannot run.
//!
//! `--detect` resets the board once (it restarts into its firmware) and writes nothing.
//! Exit code 0 means the job ended with `done` (or the dry-run plan was printed).

use std::path::PathBuf;
use std::process::ExitCode;

use firmware_flash::{
    classify, select_board, EspFlasher, FirmwareImages, FlashJob, FlashPort, Stage, Verdict,
    DEFAULT_BOARD,
};

const USAGE: &str = "usage: flash_cli (--dir <folder> | --file <merged.bin> | --detect) [--board <id>|auto] [--port COMx] [--erase-nvs] [--dry-run]";

struct Args {
    port: Option<String>,
    path: Option<PathBuf>,
    board: String,
    erase_nvs: bool,
    dry_run: bool,
    detect: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut port = None;
    let mut path = None;
    let mut board = DEFAULT_BOARD.to_string();
    let mut erase_nvs = false;
    let mut dry_run = false;
    let mut detect = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => port = Some(args.next().ok_or("--port needs a value")?),
            "--board" => board = args.next().ok_or("--board needs a value")?,
            "--dir" | "--file" => {
                let value = args.next().ok_or(format!("{arg} needs a value"))?;
                if path.replace(PathBuf::from(value)).is_some() {
                    return Err("give --dir or --file once".into());
                }
            }
            "--erase-nvs" => erase_nvs = true,
            "--dry-run" => dry_run = true,
            "--detect" => detect = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if !detect && path.is_none() {
        return Err("--dir, --file or --detect is required".into());
    }
    if port.is_none() && (detect || (!dry_run)) {
        return Err("--port is required unless --dry-run".into());
    }
    if board == "auto" && dry_run {
        return Err("--board auto reads the chip: it cannot be a --dry-run".into());
    }
    Ok(Args {
        port,
        path,
        board,
        erase_nvs,
        dry_run,
        detect,
    })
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
    let flasher = EspFlasher::new();
    let port = FlashPort::new(args.port.clone().unwrap_or_default());

    let mut board = args.board.clone();
    if args.detect || board == "auto" {
        let facts = match flasher.detect(&port) {
            Ok(facts) => facts,
            Err(err) => {
                eprintln!("error: {err}");
                if let Some(hint) = err.board_hint() {
                    eprintln!("hint: {hint}");
                }
                return ExitCode::FAILURE;
            }
        };
        println!("chip: {}", facts.summary());
        println!(
            "mac: {}   crystal: {} MHz   features: {}",
            facts.mac.as_deref().unwrap_or("unknown"),
            facts.crystal_mhz.map_or("?".into(), |m| m.to_string()),
            facts.features.join(", ")
        );
        match classify(&facts) {
            Verdict::Boards(candidates) => {
                let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
                println!("boards that fit: {}", ids.join(", "));
            }
            Verdict::Rejected(r) => println!("refused ({:?}): {}", r.kind, r.message),
        }
        if args.detect {
            return ExitCode::SUCCESS;
        }
        match select_board(&facts, None) {
            Ok(picked) => board = picked.id.clone(),
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::FAILURE;
            }
        }
        println!("board: {board}");
    }

    let Some(path) = args.path else {
        return ExitCode::from(2);
    };
    let images = match FirmwareImages::from_path(&path, &board) {
        Ok(images) => images,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let job = match FlashJob::new(&images, args.erase_nvs) {
        Ok(job) => job,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };
    println!("{}", job.plan);

    if args.dry_run {
        println!("dry run: no port opened, nothing written");
        return ExitCode::SUCCESS;
    }

    let mut last_line = String::new();
    let mut print = |p: firmware_flash::FlashProgress| {
        let line = match p.stage {
            Stage::Writing | Stage::Verifying => {
                let pct = (p.done * 100).checked_div(p.total).unwrap_or(0);
                format!(
                    "{:?} {} {pct}%{}",
                    p.stage,
                    p.segment.as_deref().unwrap_or(""),
                    p.message.map(|m| format!(" ({m})")).unwrap_or_default()
                )
            }
            Stage::Done => "done".to_string(),
            Stage::Error => format!("error: {}", p.message.unwrap_or_default()),
            other => format!("{other:?} {}", p.message.unwrap_or_default()),
        };
        if line != last_line {
            println!("{line}");
            last_line = line;
        }
    };
    match flasher.flash(&port, &job, &mut print) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if let Some(hint) = err.board_hint() {
                eprintln!("hint: {hint}");
            }
            ExitCode::FAILURE
        }
    }
}
