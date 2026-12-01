//! What the shell shares between commands, the tray, window events and the bridge's event sink.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use bridge_core::state::{FlashProgress, FlashStage};
use bridge_core::{Bridge, Settings};

use crate::settings_store::SettingsStore;

/// Last window visibility sent to the bridge (`0` = nothing sent yet).
const VIS_HIDDEN: u8 = 1;
const VIS_SHOWN: u8 = 2;

/// Called with the new settings after every save (the `settings-changed` event of the page).
type SettingsListener = Box<dyn Fn(&Settings) + Send + Sync>;

pub struct AppState {
    bridge: Mutex<Option<Arc<Bridge>>>,
    /// The shell's copy of the settings: what `get_settings` answers and what is on disk.
    settings: Mutex<Settings>,
    store: SettingsStore,
    /// Tells the page about every save, so its copy is never older than the one on disk.
    on_settings: OnceLock<SettingsListener>,
    /// `settings.app.close_to_tray`, readable from the window event handler without a lock.
    pub close_to_tray: AtomicBool,
    /// A flash is running: `flash_firmware` refuses another one.
    pub flashing: AtomicBool,
    flash_waiter: Mutex<Option<mpsc::Sender<FlashProgress>>>,
    /// The latest "est" of the latency window, for the tray's status line.
    est_ms: Mutex<Option<f64>>,
    reported_visibility: AtomicU8,
}

impl AppState {
    pub fn new(settings: Settings, store: SettingsStore) -> AppState {
        AppState {
            bridge: Mutex::new(None),
            close_to_tray: AtomicBool::new(settings.app.close_to_tray),
            settings: Mutex::new(settings),
            store,
            on_settings: OnceLock::new(),
            flashing: AtomicBool::new(false),
            flash_waiter: Mutex::new(None),
            est_ms: Mutex::new(None),
            reported_visibility: AtomicU8::new(0),
        }
    }

    // ------------------------------------------------------------- the bridge

    pub fn set_bridge(&self, bridge: Arc<Bridge>) {
        *lock(&self.bridge) = Some(bridge);
    }

    /// The bridge, for a command. It is gone only while the app exits.
    pub fn bridge(&self) -> Result<Arc<Bridge>, String> {
        lock(&self.bridge)
            .clone()
            .ok_or_else(|| "the bridge is not running (the app is closing)".to_string())
    }

    /// For the exit: after this `bridge()` fails.
    pub fn take_bridge(&self) -> Option<Arc<Bridge>> {
        lock(&self.bridge).take()
    }

    // -------------------------------------------------------------- settings

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// Who hears about every save (once; the page's event). It must not call back into the state.
    pub fn on_settings_saved(&self, listener: impl Fn(&Settings) + Send + Sync + 'static) {
        let _ = self.on_settings.set(Box::new(listener));
    }

    /// Change the settings and save them; the new copy comes back. A failed save is logged and does not undo the
    /// change: the bridge goes on with it, and the next change tries again. Every change goes through here, so the
    /// page hears about every one (Start and Stop, the port the board answered on, a choice of port or pad), told
    /// while the settings are still locked: two changes reach the page in the order they were made.
    pub fn edit_settings(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        let mut guard = lock(&self.settings);
        let before = guard.clone();
        change(&mut guard);
        self.close_to_tray
            .store(guard.app.close_to_tray, Ordering::Relaxed);
        self.persist(&guard);
        // The bridge echoes a choice the shell has already made (`BridgeEvent::Settings`): that is no change.
        if *guard != before {
            if let Some(listener) = self.on_settings.get() {
                listener(&guard);
            }
        }
        guard.clone()
    }

    /// Start or Stop saves the wish, so the next launch does the same.
    pub fn set_wish(&self, running: bool) -> Settings {
        self.edit_settings(|s| s.app.auto_start_bridge = running)
    }

    /// What the page sends with `set_settings`, merged into the shell's copy and saved. The page holds a copy that can
    /// be older than the shell's for what only the shell changes: the port or pad chosen (`select_port`, `select_pad`),
    /// the port the board answered on and the first-run flag. Those stay as the shell has them. Everything else is the
    /// page's: the mapping, the ESP32 keys, the app preferences (`auto_start_bridge` too: the page's toggle sets it, and
    /// the page's copy follows the shell's through `settings-changed`).
    pub fn apply_page_settings(&self, mut page: Settings) -> Settings {
        self.edit_settings(|current| {
            page.devices.port = current.devices.port.clone();
            page.devices.pad = current.devices.pad.clone();
            page.devices.last_port = current.devices.last_port.clone();
            page.devices.board = current.devices.board.clone();
            page.app.autostart_defaulted = current.app.autostart_defaulted;
            *current = page;
        })
    }

    /// What the bridge changed on its own: `devices.last_port` (the board answered on a port). Everything else it
    /// reports back (the port or pad chosen, the ESP32 keys reset) the shell has already applied itself, so taking
    /// the bridge's whole copy could only bring back an older value than a change still on its way to it.
    pub fn take_from_bridge(&self, from_bridge: &Settings) {
        self.edit_settings(|s| s.devices.last_port = from_bridge.devices.last_port.clone());
    }

    fn persist(&self, settings: &Settings) {
        if let Err(e) = self.store.save(settings) {
            tracing::error!(target: "app", "cannot save {}: {e}", self.store.path().display());
        }
    }

    // ----------------------------------------------------------------- flash

    /// The next `done` or `error` progress goes to `waiter` (the `flash_firmware` command waits on it).
    pub fn wait_for_flash(&self, waiter: Option<mpsc::Sender<FlashProgress>>) {
        *lock(&self.flash_waiter) = waiter;
    }

    /// Called for every progress event: only the end of the job is passed on.
    pub fn flash_progress(&self, p: &FlashProgress) {
        if matches!(p.stage, FlashStage::Done | FlashStage::Error) {
            if let Some(tx) = lock(&self.flash_waiter).take() {
                let _ = tx.send(p.clone());
            }
        }
    }

    // ------------------------------------------------------------------ misc

    pub fn set_est_ms(&self, est: Option<f64>) {
        *lock(&self.est_ms) = est;
    }

    pub fn est_ms(&self) -> Option<f64> {
        *lock(&self.est_ms)
    }

    /// Record what the bridge was told about the window. `true` when it differs from the last report: only then is a
    /// `UiVisible` command worth sending.
    pub fn visibility_changed(&self, visible: bool) -> bool {
        let now = if visible { VIS_SHOWN } else { VIS_HIDDEN };
        self.reported_visibility.swap(now, Ordering::SeqCst) != now
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_core::settings::PortId;
    use std::path::PathBuf;

    fn state(name: &str) -> (AppState, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("procon-bridge-state-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        (
            AppState::new(Settings::default(), SettingsStore::new(path.clone())),
            dir,
        )
    }

    fn port(name: &str) -> PortId {
        PortId {
            name: name.into(),
            vid: Some(0x10C4),
            pid: Some(0xEA60),
            serial: None,
        }
    }

    #[test]
    fn every_change_is_saved_and_close_to_tray_follows_it() {
        let (state, dir) = state("save");
        let saved = state.edit_settings(|s| {
            s.app.close_to_tray = false;
            s.mapping.trigger_threshold = 99;
        });
        assert_eq!(saved.mapping.trigger_threshold, 99);
        assert!(!state.close_to_tray.load(Ordering::Relaxed));
        let on_disk = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        assert!(on_disk.contains("\"trigger_threshold\": 99"), "{on_disk}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn from_the_bridge_only_the_port_it_found_is_taken() {
        let (state, dir) = state("merge");
        state.edit_settings(|s| s.mapping.trigger_threshold = 50);
        let mut theirs = Settings::default(); // an older copy: threshold still 30
        theirs.devices.last_port = Some(port("COM5"));
        theirs.devices.port = Some("COM9".into());
        state.take_from_bridge(&theirs);
        let now = state.settings();
        assert_eq!(
            now.mapping.trigger_threshold, 50,
            "a newer change is not undone"
        );
        assert_eq!(
            now.devices.port, None,
            "the choice the shell made is not undone either"
        );
        assert_eq!(now.devices.last_port, Some(port("COM5")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A state whose saves are collected, as the page would receive them.
    fn state_with_listener(name: &str) -> (AppState, PathBuf, Arc<Mutex<Vec<Settings>>>) {
        let (state, dir) = state(name);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&heard);
        state.on_settings_saved(move |s| sink.lock().unwrap().push(s.clone()));
        (state, dir, heard)
    }

    #[test]
    fn the_page_hears_about_every_save_in_order() {
        let (state, dir, heard) = state_with_listener("heard");
        state.set_wish(false);
        state.take_from_bridge(&{
            let mut s = Settings::default();
            s.devices.last_port = Some(port("COM7"));
            s
        });
        state.set_wish(true);
        let heard = heard.lock().unwrap();
        assert_eq!(heard.len(), 3, "Start/Stop and the port the bridge found");
        assert!(!heard[0].app.auto_start_bridge, "Stop is saved as false");
        assert_eq!(heard[1].devices.last_port, Some(port("COM7")));
        assert!(
            !heard[1].app.auto_start_bridge,
            "in the order they were made"
        );
        assert!(heard[2].app.auto_start_bridge);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_the_event_carries_is_what_get_settings_answers_and_what_is_on_disk() {
        let (state, dir, heard) = state_with_listener("same");
        state.set_wish(false);
        let event = heard.lock().unwrap()[0].clone();
        assert_eq!(event.to_json(), state.settings().to_json());
        let on_disk = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        assert_eq!(on_disk.trim_end(), event.to_json().trim_end());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_save_that_changes_nothing_is_not_announced() {
        let (state, dir, heard) = state_with_listener("quiet");
        // the bridge echoes the port the shell chose, and a Stop of a bridge that was already stopped
        state.set_wish(false);
        state.set_wish(false);
        state.take_from_bridge(&Settings::default());
        assert_eq!(
            heard.lock().unwrap().len(),
            1,
            "only the first Stop changed anything"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stale_copy_from_the_page_cannot_undo_what_only_the_shell_sets() {
        let (state, dir) = state("stale");
        // the page read its copy, then the shell moved on
        let page = state.settings();
        state.edit_settings(|s| {
            s.devices.port = Some("COM5".into());
            s.devices.pad = Some("pad-path".into());
            s.devices.last_port = Some(port("COM5"));
            s.devices.board = Some("esp32-devkit".into());
            s.app.autostart_defaulted = true;
        });
        let mut stale = page;
        stale.mapping.trigger_threshold = 90;
        stale.app.close_to_tray = false;
        let saved = state.apply_page_settings(stale);
        assert_eq!(saved.devices.port.as_deref(), Some("COM5"));
        assert_eq!(saved.devices.pad.as_deref(), Some("pad-path"));
        assert_eq!(saved.devices.last_port, Some(port("COM5")));
        assert_eq!(
            saved.devices.board.as_deref(),
            Some("esp32-devkit"),
            "the board override is set by select_board, not by a page copy"
        );
        assert!(saved.app.autostart_defaulted);
        assert_eq!(
            saved.mapping.trigger_threshold, 90,
            "the page's own edits are saved"
        );
        assert!(!saved.app.close_to_tray);
        assert!(
            !state.close_to_tray.load(Ordering::Relaxed),
            "and the window handler follows"
        );
        assert_eq!(state.settings().to_json(), saved.to_json());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_page_that_follows_the_events_never_sends_a_stopped_bridge_back_as_started() {
        // the page: it keeps the last copy it was told and sends that copy, edited, with every change
        let (state, dir) = state("wish");
        let page = Arc::new(Mutex::new(state.settings()));
        let copy = Arc::clone(&page);
        state.on_settings_saved(move |s| *copy.lock().unwrap() = s.clone());
        assert!(
            page.lock().unwrap().app.auto_start_bridge,
            "starts as started"
        );
        state.set_wish(false); // the user presses Stop
        let mut edit = page.lock().unwrap().clone();
        edit.mapping.deadzone = 0.2; // then moves a slider
        let saved = state.apply_page_settings(edit);
        assert!(
            !saved.app.auto_start_bridge,
            "the Stop is still there after the edit"
        );
        assert_eq!(saved.mapping.deadzone, 0.2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_change_of_visibility_is_worth_a_report() {
        let (state, dir) = state("vis");
        assert!(
            state.visibility_changed(false),
            "the first report always goes out"
        );
        assert!(!state.visibility_changed(false));
        assert!(state.visibility_changed(true));
        assert!(!state.visibility_changed(true));
        assert!(state.visibility_changed(false));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_flash_waiter_gets_the_end_of_the_job_once() {
        let (state, dir) = state("flash");
        let (tx, rx) = mpsc::channel();
        state.wait_for_flash(Some(tx));
        state.flash_progress(&FlashProgress::stage(FlashStage::Writing));
        assert!(rx.try_recv().is_err(), "progress on the way is not the end");
        state.flash_progress(&FlashProgress::error("no port"));
        let end = rx.try_recv().expect("the error reaches the waiter");
        assert_eq!(end.message.as_deref(), Some("no port"));
        state.flash_progress(&FlashProgress::stage(FlashStage::Done));
        assert!(
            rx.try_recv().is_err(),
            "the waiter is gone after the first end"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_a_bridge_commands_get_a_sentence() {
        let (state, dir) = state("nobridge");
        assert!(state
            .bridge()
            .err()
            .expect("no bridge yet")
            .contains("closing"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
