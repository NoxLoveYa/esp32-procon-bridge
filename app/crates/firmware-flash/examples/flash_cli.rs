//! Command-line front end of the flash job.
//!
//! ```text
//! flash_cli --port COM5 --dir ..\firmware\.pio\build\esp32dev [--erase-nvs]
//! flash_cli --port COM5 --file merged.bin
//! flash_cli --dry-run --dir ..\firmware\.pio\build\esp32dev     # plan only, no port is opened
//! ```
//!
//! `--dir` takes a PlatformIO build folder or a staged folder; `--file` takes one merged image.
//! A normal flash keeps the pairing; `--erase-nvs` forgets the pairing and the settings.
//! Exit code 0 means the job ended with `done` (or the dry-run plan was printed).

use std::path::PathBuf;
use std::process::ExitCode;

use firmware_flash::{EspFlasher, FirmwareImages, FlashJob, FlashPort, Stage};

const USAGE: &str = "usage: flash_cli (--dir <folder> | --file <merged.bin>) [--port COMx] [--erase-nvs] [--dry-run]";

struct Args {
    port: Option<String>,
    path: PathBuf,
    erase_nvs: bool,
    dry_run: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut port = None;
    let mut path = None;
    let mut erase_nvs = false;
    let mut dry_run = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => port = Some(args.next().ok_or("--port needs a value")?),
            "--dir" | "--file" => {
                let value = args.next().ok_or(format!("{arg} needs a value"))?;
                if path.replace(PathBuf::from(value)).is_some() {
                    return Err("give --dir or --file once".into());
                }
            }
            "--erase-nvs" => erase_nvs = true,
            "--dry-run" => dry_run = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let path = path.ok_or("--dir or --file is required")?;
    if port.is_none() && !dry_run {
        return Err("--port is required unless --dry-run".into());
    }
    Ok(Args {
        port,
        path,
        erase_nvs,
        dry_run,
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

    let images = match FirmwareImages::from_path(&args.path) {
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

    let port = FlashPort::new(args.port.unwrap_or_default());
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
    match EspFlasher::new().flash(&port, &job, &mut print) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if let Some(hint) = err.board_hint() {
                eprintln!("hint: {hint}");
            }
            ExitCode::FAILURE
        }
    }
}
