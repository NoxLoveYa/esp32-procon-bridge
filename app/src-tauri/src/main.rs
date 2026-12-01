#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Procon Bridge, the Tauri shell (design section 9): owns the `bridge-core` supervisor, forwards its events to the
//! page, answers the page's commands, and keeps the app alive in the tray. The bridge runs on its own threads, started
//! here at launch (also from autostart, with the window hidden); the page only reads snapshots and sends commands.

mod commands;
mod file_dialog;
mod firmware_bundle;
mod logging;
mod settings_store;
mod state;
mod tray;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use bridge_core::{Bridge, BridgeEvent, Command};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;

use crate::settings_store::SettingsStore;
use crate::state::AppState;

/// Tell the bridge whether somebody can see the window: shown and not minimized. Hidden to the tray and minimized
/// both count as hidden: `live` events and the PING stop, unless "keep measuring in the background" is on.
fn report_visibility(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else {
        return;
    };
    // Either call may fail while the window is being created or destroyed: then the last report stands.
    let (Ok(shown), Ok(minimized)) = (w.is_visible(), w.is_minimized()) else {
        return;
    };
    let visible = shown && !minimized;
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.visibility_changed(visible) {
        if let Ok(bridge) = state.bridge() {
            bridge.send(Command::UiVisible(visible));
        }
        tracing::info!(target: "app", "window: {}", if visible { "visible" } else { "hidden or minimized" });
    }
}

/// Not every change of the window comes with an event the app sees: a window hidden or shown by something else sends
/// neither a size nor a focus event. So the state is also read twice a second; the report only does anything when it
/// differs from the last one.
fn watch_visibility(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("window visibility".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(500));
            report_visibility(&app);
        });
}

/// Every path that surfaces the main window (start-up, tray, second launch) goes through here.
pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    report_visibility(app);
}

/// The bridge's events to the page (design section 9.2), and to the shell's own state: the latest estimate for the
/// tray, the end of a flash for the command that waits on it, the settings the bridge changed.
fn forward_events(app: &AppHandle) -> Arc<dyn Fn(BridgeEvent) + Send + Sync> {
    let app = app.clone();
    Arc::new(move |event: BridgeEvent| {
        let state = app.state::<AppState>();
        let _ = match event {
            BridgeEvent::State(s) => app.emit("bridge-state", s),
            BridgeEvent::Live(f) => app.emit("live", f),
            BridgeEvent::Latency(l) => {
                state.set_est_ms(l.est_ms);
                app.emit("latency", l)
            }
            BridgeEvent::Log(lines) => app.emit("bridge-log", lines),
            BridgeEvent::Flash(p) => {
                state.flash_progress(&p);
                app.emit("flash-progress", p)
            }
            BridgeEvent::Settings(s) => {
                state.take_from_bridge(&s);
                Ok(())
            }
            // Only for the headless example.
            BridgeEvent::LatencyLine(_) => Ok(()),
        };
    })
}

/// Stop the bridge (rumble zeroed, ports closed, timer and priority restored), then flush the log.
fn shutdown(app: &AppHandle) {
    tray::stop();
    if let Some(state) = app.try_state::<AppState>() {
        if let Some(mut bridge) = state.take_bridge() {
            // A command or the tray may hold the Arc for a moment.
            for _ in 0..50 {
                match Arc::try_unwrap(bridge) {
                    Ok(b) => {
                        b.shutdown();
                        break;
                    }
                    Err(still_shared) => {
                        bridge = still_shared;
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }
    }
    logging::flush();
}

// The crate is a dependency in every profile but only used in release builds (see `main`); naming it keeps
// the `unused_dependencies` lint of newer Cargo quiet in debug builds.
#[cfg(debug_assertions)]
use tauri_plugin_single_instance as _;

fn main() {
    let builder = tauri::Builder::default();
    // A relaunch while the app sits in the tray should surface that window, not start a second bridge.
    // Debug builds skip this so `tauri dev` still works while an installed copy is running.
    #[cfg(not(debug_assertions))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        show_main(app)
    }));

    builder
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![commands::AUTOSTART_ARG]),
        ))
        .setup(|app| {
            let handle = app.handle().clone();

            // Settings first (a damaged file never stops the app), then logging, then what the settings say.
            let store = SettingsStore::new(app.path().app_config_dir()?.join("settings.json"));
            let (settings, warnings) = store.load();
            match app.path().app_local_data_dir() {
                Ok(dir) => {
                    if let Err(e) = logging::init(&dir.join("logs")) {
                        eprintln!("[logging] {e}");
                    }
                }
                Err(e) => eprintln!("[logging] no data folder, logging to a file is off: {e}"),
            }
            tracing::info!(
                target: "app",
                "Procon Bridge {} starting{}",
                env!("CARGO_PKG_VERSION"),
                if commands::was_launched_at_startup() { " (from startup, window hidden)" } else { "" }
            );
            tracing::info!(target: "app", "settings: {}", store.path().display());
            for w in &warnings {
                tracing::warn!(target: "app", "settings: {w}");
            }
            match firmware_bundle::bundled_manifest() {
                Some(m) => tracing::info!(target: "app", "bundled firmware {} ({})", m.version, m.git),
                None => tracing::info!(target: "app", "no bundled firmware in this build"),
            }

            let auto_start_bridge = settings.app.auto_start_bridge;
            app.manage(AppState::new(settings, store));
            // Every save of the settings (Start and Stop, the port the board answered on, a choice of port, an edit)
            // goes to the page, so its copy is never older than the file: a later edit would send the old value back.
            let state = app.state::<AppState>();
            let emitter = handle.clone();
            state.on_settings_saved(move |s| {
                let _ = emitter.emit("settings-changed", s);
            });
            commands::apply_autostart_default(&handle);

            let bridge = Bridge::spawn(
                state.settings(),
                forward_events(&handle),
                Some(Arc::new(firmware_bundle::EspRunner)),
            );
            state.set_bridge(Arc::new(bridge));
            // The bridge starts by itself when the wish is saved: the page is not needed.
            if auto_start_bridge {
                state.bridge()?.send(Command::Start);
            }

            tray::build(&handle)?;

            // The window starts hidden; a login launch stays in the tray, a manual one shows it.
            if commands::was_launched_at_startup() {
                report_visibility(&handle);
            } else {
                show_main(&handle);
            }
            watch_visibility(handle);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let to_tray = window
                    .try_state::<AppState>()
                    .is_none_or(|s| s.close_to_tray.load(Ordering::Relaxed));
                if to_tray {
                    // The bridge keeps running; the tray's Quit ends the app.
                    let _ = window.hide();
                    report_visibility(window.app_handle());
                } else {
                    window.app_handle().exit(0);
                }
            }
            // Minimizing and restoring change the size and the focus; hiding and showing go through the code above.
            WindowEvent::Resized(_) | WindowEvent::Focused(_) | WindowEvent::Moved(_) => {
                report_visibility(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::start_bridge,
            commands::stop_bridge,
            commands::pair,
            commands::cancel_pair,
            commands::request_status,
            commands::get_settings,
            commands::set_settings,
            commands::reset_esp_config,
            commands::get_config_schema,
            commands::list_devices,
            commands::select_port,
            commands::select_pad,
            commands::select_board,
            commands::detect_board,
            commands::get_latency_summary,
            commands::reset_latency,
            commands::firmware_info,
            commands::pick_firmware,
            commands::flash_firmware,
            commands::get_autostart,
            commands::set_autostart,
            commands::launched_at_startup,
            commands::open_logs_folder,
            commands::set_raw_report,
            commands::get_log,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Procon Bridge")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                shutdown(app);
            }
        });
}
