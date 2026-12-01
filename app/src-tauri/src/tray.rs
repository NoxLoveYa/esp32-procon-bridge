//! The tray icon: Show, a status line, Start/Stop bridge, Pair, Start with Windows, Quit. Left click shows the window.
//! The icon, the tooltip and the status line follow the bridge's phase, looked at once a second, so a burst of state
//! changes costs one update.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bridge_core::{BridgeState, Phase};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::commands;
use crate::state::AppState;

const TRAY_ID: &str = "main";
const ID_SHOW: &str = "show";
const ID_TOGGLE: &str = "toggle";
const ID_PAIR: &str = "pair";
const ID_AUTOSTART: &str = "autostart";
const ID_QUIT: &str = "quit";

/// Ends the updater thread at exit.
static STOP: AtomicBool = AtomicBool::new(false);

/// The four state icons: grey stopped, amber searching or waiting, teal streaming, red error.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tint {
    Stopped,
    Waiting,
    Streaming,
    Error,
}

impl Tint {
    fn icon(self) -> Option<Image<'static>> {
        let bytes: &[u8] = match self {
            Tint::Stopped => include_bytes!("../icons/tray-stopped.png"),
            Tint::Waiting => include_bytes!("../icons/tray-searching.png"),
            Tint::Streaming => include_bytes!("../icons/tray-streaming.png"),
            Tint::Error => include_bytes!("../icons/tray-error.png"),
        };
        Image::from_bytes(bytes).ok()
    }
}

pub fn tint(state: &BridgeState) -> Tint {
    match state.phase {
        Phase::Stopped => Tint::Stopped,
        Phase::Streaming => Tint::Streaming,
        Phase::Error => Tint::Error,
        Phase::Searching | Phase::LinkOpen | Phase::Ready | Phase::Flashing | Phase::Detecting => {
            Tint::Waiting
        }
    }
}

/// "Streaming · player 1 · est 2.7 ms": the disabled line at the top of the menu and the tooltip.
pub fn status_line(state: &BridgeState, est_ms: Option<f64>) -> String {
    match state.phase {
        Phase::Stopped => "Stopped".to_string(),
        Phase::Searching => match &state.link_problem {
            Some(p) => p.message.clone(),
            None => "Looking for the ESP32".to_string(),
        },
        Phase::LinkOpen => "Waiting for the ESP32".to_string(),
        Phase::Ready => match &state.controller {
            Some(_) => "ESP32 ready".to_string(),
            None => "ESP32 ready · no controller".to_string(),
        },
        Phase::Flashing => "Flashing firmware".to_string(),
        Phase::Detecting => "Reading the board".to_string(),
        Phase::Error => format!("Error: {}", state.error.as_deref().unwrap_or("see the log")),
        Phase::Streaming => {
            let mut line = String::from("Streaming");
            // The low nibble of the LED byte is the solid LEDs: player 1 is bit 0.
            if let Some(player) = state
                .esp
                .as_ref()
                .and_then(|e| e.status)
                .and_then(|s| (0..4).find(|bit| s.leds >> bit & 1 == 1))
            {
                line.push_str(&format!(" · player {}", player + 1));
            }
            if let Some(est) = est_ms {
                line.push_str(&format!(" · est {est:.1} ms"));
            }
            line
        }
    }
}

struct Handles {
    tray: TrayIcon<Wry>,
    status: MenuItem<Wry>,
    toggle: MenuItem<Wry>,
    autostart: CheckMenuItem<Wry>,
}

/// What the updater last put on screen; it only touches what differs.
#[derive(Default, PartialEq, Clone)]
struct Shown {
    tint: Option<Tint>,
    line: String,
    running: Option<bool>,
    autostart: Option<bool>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, ID_SHOW, "Show Procon Bridge", true, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", "Stopped", false, None::<&str>)?;
    let toggle = MenuItem::with_id(app, ID_TOGGLE, "Start bridge", true, None::<&str>)?;
    let pair = MenuItem::with_id(app, ID_PAIR, "Pair with a Switch…", true, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(
        app,
        ID_AUTOSTART,
        "Start with Windows",
        true,
        commands::autostart_enabled(app),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, ID_QUIT, "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &status,
            &PredefinedMenuItem::separator(app)?,
            &toggle,
            &pair,
            &autostart,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    let autostart_item = autostart.clone();
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Procon Bridge")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, e| match e.id.as_ref() {
            ID_SHOW => crate::show_main(app),
            ID_TOGGLE => {
                let running = app
                    .state::<AppState>()
                    .bridge()
                    .map(|b| b.state().running)
                    .unwrap_or(false);
                if let Err(e) = commands::set_running(app, !running) {
                    tracing::warn!(target: "app", "tray: {e}");
                }
            }
            ID_PAIR => {
                // Pairing forgets the paired Switch: the page asks first, so the tray only brings it up.
                crate::show_main(app);
                let _ = app.emit("show-pairing", ());
            }
            ID_AUTOSTART => {
                // The check mark has already flipped when the event arrives.
                let want = autostart_item.is_checked().unwrap_or(false);
                if let Err(e) = commands::set_autostart_from(app, want) {
                    tracing::warn!(target: "app", "tray: Start with Windows: {e}");
                    let _ = autostart_item.set_checked(!want);
                }
            }
            ID_QUIT => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                crate::show_main(tray.app_handle());
            }
        });
    if let Some(icon) = Tint::Stopped
        .icon()
        .or_else(|| app.default_window_icon().cloned())
    {
        builder = builder.icon(icon);
    }
    let tray = builder.build(app)?;

    let handles = Handles {
        tray,
        status,
        toggle,
        autostart,
    };
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || {
            let mut shown = Shown::default();
            while !STOP.load(Ordering::Relaxed) {
                refresh(&app, &handles, &mut shown);
                std::thread::sleep(Duration::from_secs(1));
            }
        });
    Ok(())
}

fn refresh(app: &AppHandle, h: &Handles, shown: &mut Shown) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let Ok(bridge) = state.bridge() else {
        return;
    };
    let bridge_state = bridge.state();
    let line = status_line(&bridge_state, state.est_ms());
    let tint = tint(&bridge_state);

    if shown.tint != Some(tint) {
        if let Some(icon) = tint.icon() {
            let _ = h.tray.set_icon(Some(icon));
        }
        shown.tint = Some(tint);
    }
    if shown.line != line {
        let _ = h.status.set_text(&line);
        let _ = h.tray.set_tooltip(Some(format!("Procon Bridge: {line}")));
        shown.line = line;
    }
    if shown.running != Some(bridge_state.running) {
        let _ = h.toggle.set_text(if bridge_state.running {
            "Stop bridge"
        } else {
            "Start bridge"
        });
        shown.running = Some(bridge_state.running);
    }
    // The page can change it too.
    let autostart = commands::autostart_enabled(app);
    if shown.autostart != Some(autostart) {
        let _ = h.autostart.set_checked(autostart);
        shown.autostart = Some(autostart);
    }
}

/// At exit: the updater thread ends.
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_core::state::{EspState, LinkProblem, LinkProblemKind, SwitchStatus};
    use bridge_core::Settings;

    fn base() -> BridgeState {
        BridgeState::stopped(&Settings::default())
    }

    fn streaming(leds: u8) -> BridgeState {
        let mut s = base();
        s.running = true;
        s.phase = Phase::Streaming;
        s.esp = Some(EspState {
            port: "COM5".into(),
            chip: "esp32".into(),
            status: Some(SwitchStatus { state: 4, leds }),
            firmware: None,
            firmware_outdated: false,
            info: None,
            protocol: None,
        });
        s
    }

    #[test]
    fn the_status_line_names_the_player_and_the_estimate() {
        assert_eq!(
            status_line(&streaming(0x01), Some(2.71)),
            "Streaming · player 1 · est 2.7 ms"
        );
        assert_eq!(status_line(&streaming(0x04), None), "Streaming · player 3");
        assert_eq!(
            status_line(&streaming(0x00), Some(3.0)),
            "Streaming · est 3.0 ms",
            "no solid LED, no player"
        );
        assert_eq!(
            status_line(&streaming(0x10), None),
            "Streaming",
            "a flashing LED is not a player yet"
        );
    }

    #[test]
    fn the_status_line_says_what_is_missing() {
        assert_eq!(status_line(&base(), None), "Stopped");
        let mut s = base();
        s.running = true;
        s.phase = Phase::Searching;
        assert_eq!(status_line(&s, None), "Looking for the ESP32");
        s.link_problem = Some(LinkProblem {
            kind: LinkProblemKind::PortBusy,
            message: "COM3 is used by another program".into(),
        });
        assert_eq!(status_line(&s, None), "COM3 is used by another program");
        s.phase = Phase::Ready;
        assert_eq!(status_line(&s, None), "ESP32 ready · no controller");
        s.phase = Phase::Error;
        s.error = Some("the input thread stopped".into());
        assert_eq!(status_line(&s, None), "Error: the input thread stopped");
    }

    #[test]
    fn the_icon_follows_the_phase() {
        let mut s = base();
        assert_eq!(tint(&s), Tint::Stopped);
        for phase in [
            Phase::Searching,
            Phase::LinkOpen,
            Phase::Ready,
            Phase::Flashing,
            Phase::Detecting,
        ] {
            s.phase = phase;
            assert_eq!(tint(&s), Tint::Waiting, "{phase:?}");
        }
        s.phase = Phase::Detecting;
        assert_eq!(status_line(&s, None), "Reading the board");
        s.phase = Phase::Streaming;
        assert_eq!(tint(&s), Tint::Streaming);
        s.phase = Phase::Error;
        assert_eq!(tint(&s), Tint::Error);
    }

    #[test]
    fn every_state_icon_is_a_png_tauri_can_read() {
        for t in [Tint::Stopped, Tint::Waiting, Tint::Streaming, Tint::Error] {
            assert!(t.icon().is_some(), "{t:?}");
        }
    }
}
