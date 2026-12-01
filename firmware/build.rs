//! Build script of the firmware (docs/V2-DESIGN.md 3.5.4).
//!
//! - Links the ESP-IDF build that esp-idf-sys made (`embuild::espidf::sysenv::output`).
//! - Reads `../boards/$PROCON_BOARD/board.toml` through `procon-boards` and checks that this crate can
//!   build the board: the crate name, the cargo features and the chip.
//! - Writes `OUT_DIR/board.rs` (board constants), `OUT_DIR/tunables.rs` (every `PROCON_*` tunable of
//!   `procon_fw_core::tunables`, overridden from the environment and range checked) and
//!   `OUT_DIR/build_info.rs` (version, build tag, debug host).
//!
//! An unknown `PROCON_*` variable fails the build, so a typo in a tunable never goes unnoticed.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use procon_boards::Board;
use procon_fw_core::tunables::{TunableError, Tunables, DEFS};

/// `PROCON_*` names that are not tunables.
const OTHER_VARS: &[&str] = &["PROCON_BOARD", "PROCON_GIT", "PROCON_DEBUG_HOST"];

/// Cargo features that are build variants, not board features (`firmware.features` of a board.toml).
const VARIANT_FEATURES: &[&str] = &["debug-log"];

fn main() -> ExitCode {
    embuild::espidf::sysenv::output();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: procon-firmware build script: {message}");
            ExitCode::FAILURE
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn run() -> Result<(), String> {
    let manifest = PathBuf::from(env("CARGO_MANIFEST_DIR").ok_or("CARGO_MANIFEST_DIR is not set")?);
    let out = PathBuf::from(env("OUT_DIR").ok_or("OUT_DIR is not set")?);
    let boards_root = manifest.join("..").join("boards");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", boards_root.display());
    for name in OTHER_VARS
        .iter()
        .copied()
        .chain(DEFS.iter().map(|d| d.env))
        .chain(["ESP_IDF_SDKCONFIG_DEFAULTS", "MCU"])
    {
        println!("cargo:rerun-if-env-changed={name}");
    }

    let features = enabled_features();
    let debug = features.contains("debug-log");
    check_debug_pairing(debug)?;

    let board = load_board(&boards_root, &features)?;
    write(&out, "board.rs", &board_rs(&board))?;
    write(&out, "tunables.rs", &tunables_rs()?)?;
    write(&out, "build_info.rs", &build_info_rs(debug)?)?;
    Ok(())
}

/// The cargo features of this build (`CARGO_FEATURE_DEBUG_LOG` -> `debug-log`).
fn enabled_features() -> BTreeSet<String> {
    std::env::vars()
        .filter_map(|(k, _)| k.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
        .map(|f| f.to_lowercase().replace('_', "-"))
        .collect()
}

/// The feature `debug-log` and the sdkconfig layer `sdkconfig.debug` (CONFIG_PROCON_DEBUG_LOG for the shim)
/// only work together: one without the other builds a firmware that lies about itself.
fn check_debug_pairing(debug: bool) -> Result<(), String> {
    let defaults = env("ESP_IDF_SDKCONFIG_DEFAULTS").unwrap_or_default();
    let layered = defaults
        .split(';')
        .any(|p| p.trim().ends_with("sdkconfig.debug"));
    match (debug, layered) {
        (true, false) => Err(
            "feature debug-log needs the sdkconfig layer: build with --config .cargo/debug-log.toml \
             (it sets ESP_IDF_SDKCONFIG_DEFAULTS=\"sdkconfig.defaults;sdkconfig.debug\")"
                .into(),
        ),
        (false, true) => Err(
            "ESP_IDF_SDKCONFIG_DEFAULTS contains sdkconfig.debug but the feature debug-log is off: \
             add --features debug-log, or drop --config .cargo/debug-log.toml"
                .into(),
        ),
        _ => Ok(()),
    }
}

fn load_board(boards_root: &Path, features: &BTreeSet<String>) -> Result<Board, String> {
    let id = env("PROCON_BOARD").ok_or(
        "PROCON_BOARD is not set (.cargo/config.toml sets it to esp32-devkit; \
         use PROCON_BOARD=<id> for another board)",
    )?;
    let dir = boards_root.join(&id);
    if !dir.is_dir() {
        return Err(format!(
            "PROCON_BOARD={id}: there is no folder {} (boards: {})",
            dir.display(),
            board_folders(boards_root)
        ));
    }
    let board = Board::load(&dir).map_err(|errors| {
        let lines: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
        format!("board {id} is not valid: {}", lines.join("; "))
    })?;

    let package = env("CARGO_PKG_NAME").unwrap_or_default();
    if board.firmware.crate_name != package {
        return Err(format!(
            "board {id} is built by the crate {:?}, not by {package:?} (firmware.crate in board.toml)",
            board.firmware.crate_name
        ));
    }
    let wanted: BTreeSet<String> = board.firmware.features.iter().cloned().collect();
    let have: BTreeSet<String> = features
        .iter()
        .filter(|f| *f != "default" && !VARIANT_FEATURES.contains(&f.as_str()))
        .cloned()
        .collect();
    if wanted != have {
        return Err(format!(
            "board {id} needs the features {wanted:?} (firmware.features in board.toml) but this build has {have:?}: \
             build with --features {}",
            board.firmware.features.join(",")
        ));
    }
    if let Some(mcu) = env("MCU") {
        if mcu != board.chip.family {
            return Err(format!(
                "board {id} is a {} but MCU={mcu} (.cargo/config.toml): this crate builds one chip family per target",
                board.chip.family
            ));
        }
    }
    Ok(board)
}

fn board_folders(boards_root: &Path) -> String {
    let mut ids: Vec<String> = std::fs::read_dir(boards_root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    ids.sort();
    ids.join(", ")
}

fn board_rs(board: &Board) -> String {
    let (led_gpio, led_active_high) = match &board.pins.status_led {
        Some(led) => (format!("Some({})", led.gpio), led.active_high),
        None => ("None".to_owned(), true),
    };
    let mut s = String::new();
    s.push_str("// Generated by build.rs from boards/<id>/board.toml. Do not edit.\n");
    let _ = writeln!(s, "pub const BOARD_ID: &str = {:?};", board.id);
    let _ = writeln!(s, "pub const CHIP_FAMILY: &str = {:?};", board.chip.family);
    let _ = writeln!(s, "pub const LINK_UART: u8 = {};", board.link.uart);
    let _ = writeln!(s, "pub const LINK_TX_PIN: u8 = {};", board.link.tx_pin);
    let _ = writeln!(s, "pub const LINK_RX_PIN: u8 = {};", board.link.rx_pin);
    let _ = writeln!(s, "pub const LINK_BAUD: u32 = {};", board.link.baud);
    let _ = writeln!(s, "pub const STATUS_LED_GPIO: Option<u8> = {led_gpio};");
    let _ = writeln!(
        s,
        "pub const STATUS_LED_ACTIVE_HIGH: bool = {led_active_high};"
    );
    s
}

/// `PROCON_*` environment variables over `Tunables::DEFAULT`.
fn tunables_rs() -> Result<String, String> {
    let mut tunables = Tunables::DEFAULT;
    for (name, value) in std::env::vars() {
        if !name.starts_with("PROCON_") || OTHER_VARS.contains(&name.as_str()) {
            continue;
        }
        let Some(def) = DEFS.iter().find(|d| d.env == name) else {
            let known: Vec<&str> = DEFS
                .iter()
                .map(|d| d.env)
                .chain(OTHER_VARS.iter().copied())
                .collect();
            return Err(format!(
                "unknown tunable {name} (known: {}); see procon_fw_core::tunables",
                known.join(", ")
            ));
        };
        let number = parse_number(&value)
            .ok_or_else(|| format!("{name}={value:?} is not a number (decimal or 0x hex)"))?;
        tunables.set(def.field, number).map_err(|e| match e {
            TunableError::OutOfRange { min, max } => {
                format!("{name}={number} is out of range {min}..={max}")
            }
            TunableError::Unknown => format!("{name}: no such field {}", def.field),
        })?;
    }
    tunables.validate().map_err(|field| match field {
        "host_idle_ms" => format!(
            "PROCON_HOST_IDLE_MS={} is not allowed: 0 (rule off) or {} and more",
            tunables.host_idle_ms,
            Tunables::HOST_IDLE_MIN_MS
        ),
        _ => format!("the tunables are inconsistent at {field} (see Tunables::validate)"),
    })?;

    let mut s = String::new();
    s.push_str("// Generated by build.rs: PROCON_* environment variables over Tunables::DEFAULT. Do not edit.\n");
    s.push_str("pub const TUNABLES: procon_fw_core::tunables::Tunables = procon_fw_core::tunables::Tunables {\n");
    for def in DEFS {
        let value = tunables.get(def.field).unwrap_or(def.default);
        let _ = writeln!(s, "    {}: {value},", def.field);
    }
    s.push_str("};\n");
    Ok(s)
}

fn parse_number(text: &str) -> Option<u32> {
    let text = text.trim();
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

fn build_info_rs(debug: bool) -> Result<String, String> {
    let version = env("CARGO_PKG_VERSION").unwrap_or_default();
    let mut parts = version.split(|c: char| !c.is_ascii_digit());
    let mut next = |what: &str| -> Result<u8, String> {
        parts
            .next()
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| format!("CARGO_PKG_VERSION {version:?}: no {what} number below 256"))
    };
    let (major, minor, patch) = (next("major")?, next("minor")?, next("patch")?);

    let git = env("PROCON_GIT").unwrap_or_default();
    let dirty = git.ends_with("-dirty");
    if git.len() > 32 || !git.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        return Err(format!(
            "PROCON_GIT={git:?} must be at most 32 printable ASCII characters (git short sha, optional -dirty)"
        ));
    }

    let debug_host = match env("PROCON_DEBUG_HOST") {
        Some(_) if !debug => {
            return Err(
                "PROCON_DEBUG_HOST is only for the debug build (--features debug-log)".into(),
            )
        }
        Some(text) => Some(parse_bd_addr(&text)?),
        None => None,
    };

    let mut s = String::new();
    s.push_str("// Generated by build.rs. Do not edit.\n");
    let _ = writeln!(
        s,
        "pub const FW_VERSION: [u8; 3] = [{major}, {minor}, {patch}];"
    );
    let _ = writeln!(
        s,
        "pub const FW_VERSION_TEXT: &str = {:?};",
        format!("{major}.{minor}.{patch}")
    );
    let _ = writeln!(s, "pub const BUILD_TAG: &str = {git:?};");
    let _ = writeln!(s, "pub const BUILD_DIRTY: bool = {dirty};");
    let _ = writeln!(s, "pub const BUILD_DEBUG: bool = {debug};");
    match debug_host {
        Some(a) => {
            let _ = writeln!(s, "pub const DEBUG_HOST: Option<[u8; 6]> = Some({a:?});");
        }
        None => s.push_str("pub const DEBUG_HOST: Option<[u8; 6]> = None;\n"),
    }
    Ok(s)
}

/// `48:F1:EB:00:11:22`, most significant byte first.
fn parse_bd_addr(text: &str) -> Result<[u8; 6], String> {
    let bytes: Vec<u8> = text
        .split(':')
        .map(|p| u8::from_str_radix(p, 16).map_err(|_| ()))
        .collect::<Result<_, _>>()
        .map_err(|()| {
            format!("PROCON_DEBUG_HOST={text:?}: expected 6 hex bytes like 48:F1:EB:00:11:22")
        })?;
    <[u8; 6]>::try_from(bytes).map_err(|_| {
        format!("PROCON_DEBUG_HOST={text:?}: expected 6 hex bytes like 48:F1:EB:00:11:22")
    })
}

fn write(out: &Path, name: &str, content: &str) -> Result<(), String> {
    std::fs::write(out.join(name), content).map_err(|e| format!("cannot write {name}: {e}"))
}
