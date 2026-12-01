//! The commands of the page (design section 9.1, `app/src/api.ts`). Each one is a channel send to the bridge or a read
//! of what the shell keeps; none waits on the input path. The few that wait on the supervisor (`list_devices`,
//! `get_latency_summary`) and the ones that block (`flash_firmware`, `pick_firmware`) run on the blocking pool.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

use bridge_core::board::{self, BoardOption, BoardSource, DetectStatus};
use bridge_core::state::{Candidates, FlashStage, LogLine, Phase};
use bridge_core::{BridgeState, Command, Settings};
use procon_protocol::{ConfigKeyDef, CONFIG_KEYS};
use serde::{Deserialize, Serialize};
use tauri::async_runtime::spawn_blocking;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;

use crate::firmware_bundle;
use crate::state::AppState;

/// Passed to the app by the Windows startup entry: a login launch stays in the tray, a manual one shows the window.
pub const AUTOSTART_ARG: &str = "--minimized";

/// A flash writes about 600 KB at 460800 baud and verifies it; this is for a stuck job, not a slow one.
const FLASH_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// "Start with Windows" is on after the first run (once; after that the OS entry is the truth). Release builds only: a
/// developer build must not put its own exe in the Run key.
const AUTOSTART_DEFAULT_ON: bool = !cfg!(debug_assertions);

pub fn was_launched_at_startup() -> bool {
    std::env::args().any(|a| a == AUTOSTART_ARG)
}

/// The first run turns "Start with Windows" on, once (`autostart_defaulted`).
pub fn apply_autostart_default(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.settings().app.autostart_defaulted || !AUTOSTART_DEFAULT_ON {
        return;
    }
    if let Err(e) = set_autostart_inner(app, true) {
        tracing::warn!(target: "app", "cannot turn on Start with Windows at the first run: {e}");
    }
    state.edit_settings(|s| s.app.autostart_defaulted = true);
}

fn set_autostart_inner(app: &AppHandle, on: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    let res = if on {
        launcher.enable()
    } else if launcher.is_enabled().unwrap_or(false) {
        launcher.disable()
    } else {
        Ok(())
    };
    res.map_err(|e| e.to_string())
}

pub fn autostart_enabled(app: &AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

/// Turn "Start with Windows" on or off (the page and the tray share it).
pub fn set_autostart_from(app: &AppHandle, on: bool) -> Result<(), String> {
    set_autostart_inner(app, on)?;
    tracing::info!(target: "app", "Start with Windows: {}", if on { "on" } else { "off" });
    Ok(())
}

/// Start or stop the bridge. The wish is saved (`auto_start_bridge`), so the next launch does the same.
pub fn set_running(app: &AppHandle, on: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    state
        .bridge()?
        .send(if on { Command::Start } else { Command::Stop });
    state.set_wish(on);
    Ok(())
}

// ------------------------------------------------------------------- bridge

#[tauri::command]
pub fn get_state(state: State<'_, AppState>) -> Result<BridgeState, String> {
    Ok(state.bridge()?.state())
}

#[tauri::command]
pub fn start_bridge(app: AppHandle) -> Result<(), String> {
    set_running(&app, true)
}

#[tauri::command]
pub fn stop_bridge(app: AppHandle) -> Result<(), String> {
    set_running(&app, false)
}

#[tauri::command]
pub fn pair(state: State<'_, AppState>) -> Result<(), String> {
    state.bridge()?.send(Command::Pair);
    Ok(())
}

#[tauri::command]
pub fn cancel_pair(state: State<'_, AppState>) -> Result<(), String> {
    state.bridge()?.send(Command::CancelPair);
    Ok(())
}

#[tauri::command]
pub fn request_status(state: State<'_, AppState>) -> Result<(), String> {
    state.bridge()?.send(Command::RequestStatus);
    Ok(())
}

#[tauri::command]
pub fn set_raw_report(state: State<'_, AppState>, on: bool) -> Result<(), String> {
    state.bridge()?.send(Command::SetRawReport(on));
    Ok(())
}

#[tauri::command]
pub fn reset_latency(state: State<'_, AppState>) -> Result<(), String> {
    state.bridge()?.send(Command::ResetLatency);
    Ok(())
}

#[tauri::command]
pub async fn get_latency_summary(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let bridge = state.bridge()?;
    spawn_blocking(move || bridge.latency_summary())
        .await
        .map_err(|e| e.to_string())
}

/// The log ring of the bridge (the last 500 lines, oldest first): a page that opens late still shows them. The page
/// reads it after it listens to `bridge-log` and drops the lines that arrive twice.
#[tauri::command]
pub fn get_log(state: State<'_, AppState>) -> Result<Vec<LogLine>, String> {
    Ok(state.bridge()?.log_snapshot())
}

// ----------------------------------------------------------------- settings

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

/// Validated, cleaned, saved and applied live. An invalid change is refused with a sentence and nothing is changed.
/// What only the shell sets (the port or pad chosen, `last_port`, `autostart_defaulted`) is not taken from the page.
#[tauri::command]
pub fn set_settings(state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    settings.validate().map_err(|e| e.to_string())?;
    let mut incoming = settings;
    for fix in incoming.sanitize() {
        tracing::info!(target: "app", "settings: {fix}");
    }
    // The page's copy can be older than the shell's for what the shell sets itself: those fields are kept.
    let saved = state.apply_page_settings(incoming);
    state
        .bridge()?
        .send(Command::ApplySettings(Box::new(saved.clone())));
    Ok(saved)
}

#[tauri::command]
pub fn reset_esp_config(state: State<'_, AppState>) -> Result<(), String> {
    state.edit_settings(Settings::clear_esp);
    state.bridge()?.send(Command::ResetEspConfig);
    Ok(())
}

#[tauri::command]
pub fn get_config_schema() -> Vec<ConfigKeyDef> {
    CONFIG_KEYS.to_vec()
}

// ------------------------------------------------------------------ devices

#[tauri::command]
pub async fn list_devices(state: State<'_, AppState>) -> Result<Candidates, String> {
    let bridge = state.bridge()?;
    spawn_blocking(move || bridge.list_devices())
        .await
        .map_err(|e| e.to_string())
}

/// `null` = automatic.
#[tauri::command]
pub fn select_port(state: State<'_, AppState>, id: Option<String>) -> Result<(), String> {
    state.edit_settings(|s| s.devices.port = id.clone());
    state.bridge()?.send(Command::SelectPort(id));
    Ok(())
}

#[tauri::command]
pub fn select_pad(state: State<'_, AppState>, id: Option<String>) -> Result<(), String> {
    state.edit_settings(|s| s.devices.pad = id.clone());
    state.bridge()?.send(Command::SelectPad(id));
    Ok(())
}

// ----------------------------------------------------------------- firmware

#[derive(Serialize)]
pub struct FirmwareInfo {
    bundled: Option<firmware_flash::BundleSummary>,
    /// The firmware version on the board: the INFO frame's, else the last boot LOG seen this session (a firmware
    /// without INFO only prints it when the board restarts while the app has the port).
    device: Option<String>,
    /// Every board the app offers (the registry): the override list of the Firmware panel.
    boards: Vec<BoardOption>,
}

#[tauri::command]
pub fn firmware_info(state: State<'_, AppState>) -> Result<FirmwareInfo, String> {
    Ok(FirmwareInfo {
        bundled: firmware_bundle::bundled_manifest(),
        device: state.bridge()?.state().esp.and_then(|e| e.firmware),
        boards: board::options(),
    })
}

/// The board override: `null` = the app decides (firmware INFO, chip detection). An id the registry does not offer is
/// refused with a sentence and nothing is changed.
#[tauri::command]
pub fn select_board(state: State<'_, AppState>, id: Option<String>) -> Result<(), String> {
    if let Some(id) = &id {
        if !board::is_offered(id) {
            return Err(bridge_core::settings::SettingsError::UnknownBoard(id.clone()).to_string());
        }
    }
    state.edit_settings(|s| s.devices.board = id.clone());
    state.bridge()?.send(Command::SelectBoard(id));
    Ok(())
}

/// "Detect board": read the chip with espflash (the bridge lets go of the port, the ESP32 restarts once). The answer
/// is `bridge-state.detect`.
#[tauri::command]
pub fn detect_board(state: State<'_, AppState>) -> Result<(), String> {
    if state.flashing.load(Ordering::SeqCst) {
        return Err("A flash is running: wait for it to finish.".to_string());
    }
    state.bridge()?.send(Command::DetectBoard);
    Ok(())
}

/// The native file dialog: any file of a firmware build folder, or a merged image. `null` when cancelled.
#[tauri::command]
pub async fn pick_firmware(window: WebviewWindow) -> Result<Option<String>, String> {
    let owner = window.hwnd().ok().map(|h| h.0 as isize);
    spawn_blocking(move || crate::file_dialog::pick_firmware(owner))
        .await
        .map_err(|e| e.to_string())?
}

/// `"bundled"` or `{ "path": "..." }`.
#[derive(Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum FlashSource {
    Bundled,
    Path(String),
}

/// Flash and resolve when the job ends (progress comes as `flash-progress` events). Every check runs before the bridge is
/// asked to let go of the port; one flash at a time.
#[tauri::command(rename_all = "snake_case")]
pub async fn flash_firmware(
    app: AppHandle,
    source: FlashSource,
    erase_nvs: bool,
) -> Result<(), String> {
    if app
        .state::<AppState>()
        .flashing
        .swap(true, Ordering::SeqCst)
    {
        return Err("A flash is already running.".to_string());
    }
    spawn_blocking(move || run_flash(&app.state::<AppState>(), source, erase_nvs))
        .await
        .map_err(|e| e.to_string())?
}

/// Lets the next flash start, whatever the job did (a panic included).
struct FlashFlag<'a>(&'a AppState);

impl Drop for FlashFlag<'_> {
    fn drop(&mut self) {
        self.0.wait_for_flash(None);
        self.0.flashing.store(false, Ordering::SeqCst);
    }
}

/// What a flash does about the board (V2-DESIGN 5.6, 5.7), from the bridge's state.
#[derive(Debug, PartialEq, Eq)]
enum FlashBoard {
    /// Flash the images of this board.
    Use(String),
    /// Only a guess so far (a firmware without INFO, the USB chip) or nothing: read the chip first.
    Detect,
    /// No image can be right: say why.
    Refuse(String),
}

/// The board for a flash. An override, the firmware's INFO and a chip reading are certain enough; a guess is
/// confirmed by reading the chip first (the flash job reads it again and refuses a mismatch before any write).
fn flash_board(s: &BridgeState) -> FlashBoard {
    match &s.board {
        Some(b) if matches!(b.source, BoardSource::Assumed) => FlashBoard::Detect,
        Some(b) if !b.known => FlashBoard::Refuse(format!(
            "The firmware says its board is \"{}\", which this app does not know. Choose a board under Board, or use \"Flash from file\" with an image for it.",
            b.id
        )),
        Some(b) => FlashBoard::Use(b.id.clone()),
        None if s.detect.status == DetectStatus::Unsupported => {
            FlashBoard::Refuse(s.detect.message.clone().unwrap_or_default())
        }
        None => FlashBoard::Detect,
    }
}

/// A chip reading is on its way (or just ended): wait for it, at most `limit`.
fn wait_for_detect(
    bridge: &bridge_core::Bridge,
    before: &BridgeState,
    limit: Duration,
) -> BridgeState {
    let start = std::time::Instant::now();
    let mut started = false;
    loop {
        let s = bridge.state();
        let running = s.phase == Phase::Detecting;
        started |= running;
        let changed = s.detect != before.detect;
        if !running && (started || changed) {
            return s;
        }
        // It never started (no port, no flasher): the state already says why, or nothing changed.
        if start.elapsed() > limit || (!started && start.elapsed() > Duration::from_secs(3)) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The board id this flash is for, reading the chip first when the board is only guessed.
fn board_for_flash(bridge: &bridge_core::Bridge) -> Result<String, String> {
    let mut s = bridge.state();
    match flash_board(&s) {
        FlashBoard::Use(id) => return Ok(id),
        FlashBoard::Refuse(why) => return Err(why),
        FlashBoard::Detect => {}
    }
    bridge.send(Command::DetectBoard);
    s = wait_for_detect(bridge, &s, Duration::from_secs(90));
    match flash_board(&s) {
        FlashBoard::Use(id) => Ok(id),
        FlashBoard::Refuse(why) => Err(why),
        // The chip could not be read (or nothing says): the guess stands, and the flash job reads the chip
        // itself and refuses before any write if it does not fit. With no guess there is nothing to flash.
        FlashBoard::Detect => match (&s.board, &s.detect.message) {
            (Some(b), _) => Ok(b.id.clone()),
            (None, Some(why)) => Err(why.clone()),
            (None, None) => Err(
                "The board could not be identified: use Detect board, or choose it under Board."
                    .to_string(),
            ),
        },
    }
}

fn run_flash(state: &AppState, source: FlashSource, erase_nvs: bool) -> Result<(), String> {
    let _flag = FlashFlag(state);
    let bridge = state.bridge()?;
    let board = board_for_flash(&bridge)?;
    let (images, what) = match &source {
        FlashSource::Bundled => (
            firmware_bundle::bundled_images_for(&board)?,
            format!("bundled for {board}"),
        ),
        FlashSource::Path(p) => (
            firmware_bundle::images_from_path_for(&PathBuf::from(p), &board)?,
            format!("from {p} for {board}"),
        ),
    };
    let job = firmware_bundle::make_job(&images, erase_nvs, &what)?;
    let (tx, rx) = mpsc::channel();
    state.wait_for_flash(Some(tx));
    bridge.send(Command::Flash(job));
    match rx.recv_timeout(FLASH_TIMEOUT) {
        Ok(end) if end.stage == FlashStage::Done => Ok(()),
        Ok(end) => Err(end
            .message
            .unwrap_or_else(|| "The flash failed.".to_string())),
        Err(_) => {
            Err("The flash did not finish in 10 minutes. Check the log, then retry.".to_string())
        }
    }
}

// ---------------------------------------------------------------- app level

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, on: bool) -> Result<(), String> {
    set_autostart_from(&app, on)
}

#[tauri::command]
pub fn launched_at_startup() -> bool {
    was_launched_at_startup()
}

/// Where the log files are.
pub fn logs_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|d| d.join("logs"))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_logs_folder(app: AppHandle) -> Result<(), String> {
    let dir = logs_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer.exe")
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("cannot open {}: {e}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flash_source_reads_the_two_shapes_the_page_sends() {
        assert!(matches!(
            serde_json::from_str::<FlashSource>("\"bundled\"").unwrap(),
            FlashSource::Bundled
        ));
        match serde_json::from_str::<FlashSource>("{\"path\":\"C:\\\\fw\"}").unwrap() {
            FlashSource::Path(p) => assert_eq!(p, "C:\\fw"),
            other => panic!("{other:?}"),
        }
        assert!(serde_json::from_str::<FlashSource>("\"folder\"").is_err());
    }

    #[test]
    fn the_schema_is_the_protocol_table() {
        let schema = get_config_schema();
        assert_eq!(schema.len(), CONFIG_KEYS.len());
        let json = serde_json::to_value(&schema).unwrap();
        assert_eq!(json[0]["name"], "gap");
        assert!(json[0]["options"].is_array());
        assert_eq!(
            json[0]["applies"],
            serde_json::to_value(CONFIG_KEYS[0].applies).unwrap()
        );
    }

    #[test]
    fn the_startup_argument_is_the_one_the_design_names() {
        assert_eq!(AUTOSTART_ARG, "--minimized");
    }

    // ---------------------------------------------------------------- the board of a flash

    use bridge_core::board::{BoardChoice, DetectView, Detected};
    use firmware_flash::DeviceFacts;

    fn state_with(board: Option<(&str, BoardSource, bool)>, detect: DetectView) -> BridgeState {
        let mut s = BridgeState::stopped(&Settings::default());
        s.board = board.map(|(id, source, known)| BoardChoice {
            id: id.to_string(),
            name: id.to_string(),
            source,
            known,
        });
        s.detect = detect;
        s
    }

    fn facts(chip: &str, features: &[&str]) -> DeviceFacts {
        DeviceFacts {
            chip: chip.into(),
            revision: Some((3, 1)),
            flash_size: Some(4 << 20),
            features: features.iter().map(|s| (*s).into()).collect(),
            mac: None,
            crystal_mhz: None,
        }
    }

    #[test]
    fn a_certain_board_is_flashed_a_guess_is_confirmed_by_reading_the_chip() {
        for source in [
            BoardSource::Override,
            BoardSource::Firmware,
            BoardSource::Detected,
        ] {
            assert_eq!(
                flash_board(&state_with(
                    Some(("esp32-devkit", source, true)),
                    DetectView::idle()
                )),
                FlashBoard::Use("esp32-devkit".into()),
                "{source:?}"
            );
        }
        // a legacy firmware or the USB chip only suggest the board
        assert_eq!(
            flash_board(&state_with(
                Some(("esp32-devkit", BoardSource::Assumed, true)),
                DetectView::idle()
            )),
            FlashBoard::Detect
        );
        // nothing says: read the chip
        assert_eq!(
            flash_board(&state_with(None, DetectView::idle())),
            FlashBoard::Detect
        );
    }

    #[test]
    fn a_chip_that_cannot_run_the_bridge_refuses_the_flash_with_its_sentence() {
        let d = Detected::new(
            "COM5",
            facts("esp32s3", &["WiFi", "BLE", "Dual Core", "240MHz"]),
        );
        let refused = flash_board(&state_with(None, DetectView::of(&d)));
        let FlashBoard::Refuse(why) = refused else {
            panic!("{refused:?}")
        };
        assert!(
            why.starts_with("ESP32-S3 has Bluetooth LE only, not Bluetooth Classic"),
            "{why}"
        );
        assert!(
            why.ends_with("Use a classic ESP32 board (ESP32-WROOM-32)."),
            "{why}"
        );
    }

    #[test]
    fn a_board_the_firmware_names_but_this_app_does_not_know_is_not_flashed_blindly() {
        let s = state_with(
            Some(("future-board", BoardSource::Firmware, false)),
            DetectView::idle(),
        );
        let FlashBoard::Refuse(why) = flash_board(&s) else {
            panic!("expected a refusal")
        };
        assert!(
            why.contains("future-board") && why.contains("Choose a board"),
            "{why}"
        );
        // an override, even for a board the firmware does not name, is the user's word
        let s = state_with(
            Some(("esp32-devkit", BoardSource::Override, true)),
            DetectView::idle(),
        );
        assert_eq!(flash_board(&s), FlashBoard::Use("esp32-devkit".into()));
    }

    #[test]
    fn the_default_board_of_the_flash_crate_is_the_one_a_legacy_firmware_gets() {
        // 0.2.x firmware predates INFO and only ever ran on this board: the two crates must agree.
        assert_eq!(
            bridge_core::board::LEGACY_BOARD,
            firmware_flash::DEFAULT_BOARD
        );
    }
}
