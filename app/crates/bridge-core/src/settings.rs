//! The persisted settings (design section 7.2): the type, its defaults, validation and the lenient
//! loader. The Tauri shell stores `Settings` as JSON (`settings.json`, atomic write) and the supervisor
//! applies it; this module does no I/O.
//!
//! ESP32 keys are stored as "unset = firmware default": a key is in `esp` only when the user set it, so
//! new firmware defaults apply without an app change.
//!
//! Two entry points for untrusted input:
//! - [`Settings::validate`] is strict (what `set_settings` uses): the first problem comes back as one
//!   sentence for the UI, nothing is changed.
//! - [`Settings::from_json_lenient`] / [`Settings::sanitize`] (what loading a file uses): every bad
//!   field falls back to its default, unknown fields and unknown or out-of-range ESP32 keys are dropped,
//!   and each fix is returned as a warning to log.

use std::collections::BTreeMap;

use procon_protocol::{key_by_name, CFG_RESET, CONFIG_KEYS};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::convert::{ConvSettings, Layout, DEFAULT_TRIGGER_THRESHOLD};
use crate::parse::Format;

/// Version written to `Settings.version`.
pub const SETTINGS_VERSION: u32 = 1;

/// Highest accepted deadzone is just below this (`0 <= d < 0.9`, like `bridge.py --deadzone`).
pub const DEADZONE_LIMIT: f64 = 0.9;

/// Why a settings change was refused. `Display` is the sentence for the user.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum SettingsError {
    #[error("deadzone must be 0 or more and below 0.9, got {0}")]
    Deadzone(f64),
    #[error("unknown ESP32 setting '{0}': use {keys}", keys = esp_key_list())]
    UnknownEspKey(String),
    #[error("{name} must be {min}..{max}, got {value}")]
    EspRange {
        name: String,
        min: u16,
        max: u16,
        value: u16,
    },
}

fn esp_key_list() -> String {
    CONFIG_KEYS
        .iter()
        .map(|k| format!("{}={}..{}", k.name, k.min, k.max))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mapping {
    pub layout: Layout,
    /// `0 <= d < 0.9`.
    pub deadzone: f64,
    pub trigger_threshold: u8,
    pub rumble: bool,
}

impl Default for Mapping {
    fn default() -> Self {
        Mapping {
            layout: Layout::Positional,
            deadzone: 0.0,
            trigger_threshold: DEFAULT_TRIGGER_THRESHOLD,
            rumble: true,
        }
    }
}

/// An ESP32 serial port as remembered between runs: matched by VID:PID + USB serial number first, then
/// by name (design section 7.4).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PortId {
    pub name: String,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub serial: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Devices {
    /// `None` = auto.
    pub port: Option<String>,
    /// HID path; `None` = auto.
    pub pad: Option<String>,
    /// Open only this VID:PID (hex in the UI), all interfaces.
    pub vidpid: Option<(u16, u16)>,
    /// Force the report layout.
    pub format: Option<Format>,
    pub last_port: Option<PortId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPrefs {
    pub auto_start_bridge: bool,
    pub close_to_tray: bool,
    pub measure_in_background: bool,
    /// The "launch on Windows startup" default was applied once.
    pub autostart_defaulted: bool,
}

impl Default for AppPrefs {
    fn default() -> Self {
        AppPrefs {
            auto_start_bridge: true,
            close_to_tray: true,
            measure_in_background: false,
            autostart_defaulted: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    pub mapping: Mapping,
    /// ESP32 key name (`gap`, `mode`, `gyro`, `sniff`) -> value. Absent = the firmware's default.
    pub esp: BTreeMap<String, u16>,
    pub devices: Devices,
    pub app: AppPrefs,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SETTINGS_VERSION,
            mapping: Mapping::default(),
            esp: BTreeMap::new(),
            devices: Devices::default(),
            app: AppPrefs::default(),
        }
    }
}

fn take<T: DeserializeOwned>(
    obj: &Map<String, Value>,
    key: &str,
    path: &str,
    default: T,
    warn: &mut Vec<String>,
) -> T {
    match obj.get(key) {
        None => default,
        Some(v) => serde_json::from_value(v.clone()).unwrap_or_else(|e| {
            warn.push(format!("{path}{key}: {e}; using the default"));
            default
        }),
    }
}

fn section<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
    warn: &mut Vec<String>,
) -> Option<&'a Map<String, Value>> {
    match obj.get(key)? {
        Value::Object(m) => Some(m),
        Value::Null => None,
        _ => {
            warn.push(format!("{key}: not an object; using the defaults"));
            None
        }
    }
}

impl Settings {
    /// The conversion settings `bridge-input` needs.
    pub fn conv_settings(&self) -> ConvSettings {
        ConvSettings {
            layout: self.mapping.layout,
            deadzone: self.mapping.deadzone,
            trigger_threshold: self.mapping.trigger_threshold,
            rumble: self.mapping.rumble,
        }
    }

    /// The ESP32 keys the user has set as `(key id, value)`, in key table order: what the supervisor
    /// sends as CONFIG frames when the link is ready. Unset keys are not sent (firmware default).
    /// Unknown names are skipped.
    pub fn config_frames(&self) -> Vec<(u8, u16)> {
        CONFIG_KEYS
            .iter()
            .filter_map(|k| self.esp.get(k.name).map(|v| (k.id, *v)))
            .collect()
    }

    /// The user's value of an ESP32 key, `None` = firmware default.
    pub fn esp_value(&self, name: &str) -> Option<u16> {
        self.esp.get(name).copied()
    }

    /// Set an ESP32 key; refused for an unknown name or a value out of range.
    pub fn set_esp(&mut self, name: &str, value: u16) -> Result<(), SettingsError> {
        let key = key_by_name(name).ok_or_else(|| SettingsError::UnknownEspKey(name.to_owned()))?;
        if !key.contains(value) {
            return Err(SettingsError::EspRange {
                name: name.to_owned(),
                min: key.min,
                max: key.max,
                value,
            });
        }
        self.esp.insert(name.to_owned(), value);
        Ok(())
    }

    /// Back to the firmware default for one key; `true` when it was set.
    pub fn unset_esp(&mut self, name: &str) -> bool {
        self.esp.remove(name).is_some()
    }

    /// Back to the firmware defaults for every key.
    pub fn clear_esp(&mut self) {
        self.esp.clear();
    }

    /// Strict check of a change coming from the UI. The first problem comes back as one sentence.
    pub fn validate(&self) -> Result<(), SettingsError> {
        let d = self.mapping.deadzone;
        if !d.is_finite() || !(0.0..DEADZONE_LIMIT).contains(&d) {
            return Err(SettingsError::Deadzone(d));
        }
        for (name, value) in &self.esp {
            let key =
                key_by_name(name).ok_or_else(|| SettingsError::UnknownEspKey(name.clone()))?;
            if !key.contains(*value) {
                return Err(SettingsError::EspRange {
                    name: name.clone(),
                    min: key.min,
                    max: key.max,
                    value: *value,
                });
            }
        }
        Ok(())
    }

    /// Fix whatever [`validate`](Self::validate) would refuse, the way loading a file does: a bad
    /// deadzone goes back to 0, unknown or out-of-range ESP32 keys are dropped (= firmware default),
    /// empty device strings become `None`, the version is current. Returns one warning per fix.
    pub fn sanitize(&mut self) -> Vec<String> {
        let mut warn = Vec::new();
        let d = self.mapping.deadzone;
        if !d.is_finite() || !(0.0..DEADZONE_LIMIT).contains(&d) {
            warn.push(format!("mapping.deadzone {d} is outside 0..0.9; using 0"));
            self.mapping.deadzone = 0.0;
        }
        self.esp.retain(|name, value| match key_by_name(name) {
            None => {
                warn.push(format!("esp.{name}: unknown ESP32 setting; dropped"));
                false
            }
            Some(k) if !k.contains(*value) => {
                warn.push(format!(
                    "esp.{name}: {value} is outside {}..{}; using the firmware default",
                    k.min, k.max
                ));
                false
            }
            Some(_) => true,
        });
        for (label, field) in [
            ("devices.port", &mut self.devices.port),
            ("devices.pad", &mut self.devices.pad),
        ] {
            if field.as_deref().is_some_and(|s| s.trim().is_empty()) {
                warn.push(format!("{label}: empty; using automatic selection"));
                *field = None;
            }
        }
        if self.version > SETTINGS_VERSION {
            warn.push(format!(
                "settings were written by a newer version ({}); unknown parts are ignored",
                self.version
            ));
        }
        self.version = SETTINGS_VERSION;
        warn
    }

    /// Load from JSON text without ever failing: broken text gives the defaults, a field of the wrong
    /// type or value goes back to its default, unknown fields are dropped. Returns the settings and one
    /// warning per fix.
    pub fn from_json_lenient(text: &str) -> (Settings, Vec<String>) {
        match serde_json::from_str::<Value>(text) {
            Ok(v) => Settings::from_value_lenient(&v),
            Err(e) => (
                Settings::default(),
                vec![format!(
                    "settings file is not valid JSON ({e}); using the defaults"
                )],
            ),
        }
    }

    /// [`from_json_lenient`](Self::from_json_lenient) for a parsed value.
    pub fn from_value_lenient(v: &Value) -> (Settings, Vec<String>) {
        let mut warn = Vec::new();
        let mut s = Settings::default();
        let Value::Object(obj) = v else {
            return (
                s,
                vec!["settings are not a JSON object; using the defaults".to_owned()],
            );
        };
        s.version = take(obj, "version", "", s.version, &mut warn);
        if let Some(m) = section(obj, "mapping", &mut warn) {
            let d = Mapping::default();
            s.mapping = Mapping {
                layout: take(m, "layout", "mapping.", d.layout, &mut warn),
                deadzone: take(m, "deadzone", "mapping.", d.deadzone, &mut warn),
                trigger_threshold: take(
                    m,
                    "trigger_threshold",
                    "mapping.",
                    d.trigger_threshold,
                    &mut warn,
                ),
                rumble: take(m, "rumble", "mapping.", d.rumble, &mut warn),
            };
        }
        if let Some(e) = section(obj, "esp", &mut warn) {
            for (name, value) in e {
                match serde_json::from_value::<u16>(value.clone()) {
                    Ok(n) => {
                        s.esp.insert(name.clone(), n);
                    }
                    Err(err) => warn.push(format!("esp.{name}: {err}; using the firmware default")),
                }
            }
        }
        if let Some(d) = section(obj, "devices", &mut warn) {
            s.devices = Devices {
                port: take(d, "port", "devices.", None, &mut warn),
                pad: take(d, "pad", "devices.", None, &mut warn),
                vidpid: take(d, "vidpid", "devices.", None, &mut warn),
                format: take(d, "format", "devices.", None, &mut warn),
                last_port: take(d, "last_port", "devices.", None, &mut warn),
            };
        }
        if let Some(a) = section(obj, "app", &mut warn) {
            let d = AppPrefs::default();
            s.app = AppPrefs {
                auto_start_bridge: take(
                    a,
                    "auto_start_bridge",
                    "app.",
                    d.auto_start_bridge,
                    &mut warn,
                ),
                close_to_tray: take(a, "close_to_tray", "app.", d.close_to_tray, &mut warn),
                measure_in_background: take(
                    a,
                    "measure_in_background",
                    "app.",
                    d.measure_in_background,
                    &mut warn,
                ),
                autostart_defaulted: take(
                    a,
                    "autostart_defaulted",
                    "app.",
                    d.autostart_defaulted,
                    &mut warn,
                ),
            };
        }
        warn.extend(s.sanitize());
        (s, warn)
    }

    /// The JSON the shell writes to `settings.json` (pretty, stable key order).
    pub fn to_json(&self) -> String {
        // Serialising plain data cannot fail.
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

/// `--set` / `headless --set` argument -> `[(config key, value)]`: `gap=8`, `mode=1`, `gyro=2`,
/// `sniff=1`, `reset` (or `reset=<n>`, the value is ignored); comma-separated lists are fine too. Port
/// of `bridge.py parse_set`, with the same error texts; the keys come from the CONFIG table.
pub fn parse_set(text: &str) -> Result<Vec<(u8, u16)>, String> {
    let mut out = Vec::new();
    for item in text.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (name, sep, val) = match item.split_once('=') {
            Some((n, v)) => (n, true, v),
            None => (item, false, ""),
        };
        let name = name.trim().to_lowercase();
        if name == "reset" {
            if sep && val.trim().parse::<i64>().is_err() {
                return Err("reset takes no value (or a number that is ignored)".to_owned());
            }
            out.push((CFG_RESET, 0));
            continue;
        }
        let Some(key) = key_by_name(&name) else {
            return Err(format!(
                "unknown key '{name}': use {} or reset",
                esp_key_list()
            ));
        };
        let Ok(value) = val.trim().parse::<i64>() else {
            return Err(format!("{name} needs a number, e.g. {name}={}", key.min));
        };
        if value < i64::from(key.min) || value > i64::from(key.max) {
            return Err(format!("{name} must be {}..{}", key.min, key.max));
        }
        out.push((key.id, value as u16));
    }
    if out.is_empty() {
        return Err("empty --set value".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use procon_protocol::{CFG_GAP, CFG_GYRO, CFG_MODE, CFG_SNIFF};
    use serde_json::json;

    #[test]
    fn defaults_are_the_design_defaults() {
        let s = Settings::default();
        assert_eq!(s.version, 1);
        assert_eq!(s.mapping.layout, Layout::Positional);
        assert_eq!(
            (
                s.mapping.deadzone,
                s.mapping.trigger_threshold,
                s.mapping.rumble
            ),
            (0.0, 30, true)
        );
        assert!(
            s.esp.is_empty(),
            "no ESP32 key is set: the firmware defaults apply"
        );
        assert_eq!(s.devices, Devices::default());
        assert_eq!(
            s.app,
            AppPrefs {
                auto_start_bridge: true,
                close_to_tray: true,
                measure_in_background: false,
                autostart_defaulted: false
            }
        );
        assert!(s.validate().is_ok());
        assert_eq!(s.conv_settings(), ConvSettings::default());
    }

    #[test]
    fn json_shape_is_the_one_the_front_end_expects() {
        let mut s = Settings::default();
        s.esp.insert("gap".into(), 8);
        s.devices.vidpid = Some((0x054C, 0x0CE6));
        s.devices.format = Some(Format::Ds4);
        s.devices.last_port = Some(PortId {
            name: "COM5".into(),
            vid: Some(0x10C4),
            pid: Some(0xEA60),
            serial: None,
        });
        let v: Value = serde_json::from_str(&s.to_json()).unwrap();
        assert_eq!(
            v,
            json!({
                "version": 1,
                "mapping": { "layout": "positional", "deadzone": 0.0, "trigger_threshold": 30, "rumble": true },
                "esp": { "gap": 8 },
                "devices": {
                    "port": null, "pad": null, "vidpid": [0x054C, 0x0CE6], "format": "ds4",
                    "last_port": { "name": "COM5", "vid": 0x10C4, "pid": 0xEA60, "serial": null }
                },
                "app": {
                    "auto_start_bridge": true, "close_to_tray": true,
                    "measure_in_background": false, "autostart_defaulted": false
                }
            })
        );
        let (back, warnings) = Settings::from_json_lenient(&s.to_json());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, s);
    }

    #[test]
    fn an_empty_object_and_unknown_fields_load_as_defaults() {
        let (s, w) = Settings::from_json_lenient("{}");
        assert_eq!((s, w), (Settings::default(), vec![]));
        let (s, w) =
            Settings::from_json_lenient(r#"{"mapping":{"layout":"label","future":1},"extra":[1]}"#);
        assert_eq!(s.mapping.layout, Layout::Label);
        assert!(w.is_empty(), "{w:?}");
    }

    #[test]
    fn deadzone_range_edges() {
        let with = |d: f64| {
            let mut s = Settings::default();
            s.mapping.deadzone = d;
            s.validate()
        };
        assert!(with(0.0).is_ok());
        assert!(with(0.89).is_ok());
        assert!(with(0.8999).is_ok());
        assert_eq!(with(0.9), Err(SettingsError::Deadzone(0.9)));
        assert_eq!(with(-0.01), Err(SettingsError::Deadzone(-0.01)));
        assert!(with(f64::NAN).is_err());
        assert!(with(f64::INFINITY).is_err());
        assert!(with(1.0).unwrap_err().to_string().contains("below 0.9"));
    }

    #[test]
    fn every_esp_key_range_edge_is_checked_against_the_table() {
        for key in CONFIG_KEYS {
            let mut s = Settings::default();
            assert!(s.set_esp(key.name, key.min).is_ok(), "{} min", key.name);
            assert!(s.set_esp(key.name, key.max).is_ok(), "{} max", key.name);
            assert!(s.validate().is_ok());
            assert!(
                s.set_esp(key.name, key.max + 1).is_err(),
                "{} max+1",
                key.name
            );
            if key.min > 0 {
                assert!(
                    s.set_esp(key.name, key.min - 1).is_err(),
                    "{} min-1",
                    key.name
                );
            }
            // The same edges through `validate` (what `set_settings` runs).
            let mut raw = Settings::default();
            raw.esp.insert(key.name.to_owned(), key.max + 1);
            assert_eq!(
                raw.validate().unwrap_err().to_string(),
                format!(
                    "{} must be {}..{}, got {}",
                    key.name,
                    key.min,
                    key.max,
                    key.max + 1
                )
            );
        }
        let mut s = Settings::default();
        assert_eq!(
            s.set_esp("speed", 3).unwrap_err().to_string(),
            "unknown ESP32 setting 'speed': use gap=1..100, mode=0..1, gyro=0..2, sniff=0..1"
        );
        s.esp.insert("speed".into(), 3);
        assert!(matches!(s.validate(), Err(SettingsError::UnknownEspKey(_))));
    }

    #[test]
    fn set_and_unset_esp_keys_mean_firmware_default_when_absent() {
        let mut s = Settings::default();
        assert_eq!(s.esp_value("gap"), None);
        s.set_esp("gap", 8).unwrap();
        s.set_esp("sniff", 1).unwrap();
        assert_eq!(s.esp_value("gap"), Some(8));
        assert!(s.unset_esp("gap"));
        assert!(!s.unset_esp("gap"));
        assert_eq!(s.esp_value("gap"), None);
        s.clear_esp();
        assert!(s.esp.is_empty());
    }

    #[test]
    fn config_frames_list_only_the_set_keys_in_table_order() {
        let mut s = Settings::default();
        assert!(s.config_frames().is_empty());
        s.set_esp("sniff", 1).unwrap();
        s.set_esp("gap", 4).unwrap();
        s.set_esp("gyro", 2).unwrap();
        s.esp.insert("bogus".into(), 1);
        assert_eq!(
            s.config_frames(),
            [(CFG_GAP, 4), (CFG_GYRO, 2), (CFG_SNIFF, 1)]
        );
        s.set_esp("mode", 0).unwrap();
        assert_eq!(s.config_frames()[1], (CFG_MODE, 0));
    }

    #[test]
    fn broken_json_loads_as_the_defaults_with_a_warning() {
        let (s, w) = Settings::from_json_lenient("{ not json");
        assert_eq!(s, Settings::default());
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("not valid JSON"));
        let (s, w) = Settings::from_json_lenient("[1,2]");
        assert_eq!((s, w.len()), (Settings::default(), 1));
    }

    #[test]
    fn invalid_values_fall_back_one_field_at_a_time() {
        let text = r#"{
            "mapping": { "layout": "diagonal", "deadzone": 5, "trigger_threshold": 256, "rumble": false },
            "esp": { "gap": 8, "mode": 7, "speed": 3, "gyro": "high", "sniff": -1 },
            "devices": { "port": "", "pad": 5, "vidpid": [1, 2], "format": "ds5" },
            "app": { "auto_start_bridge": "yes", "close_to_tray": false }
        }"#;
        let (s, w) = Settings::from_json_lenient(text);
        let joined = w.join("\n");
        assert_eq!(s.mapping.layout, Layout::Positional, "{joined}");
        assert_eq!(s.mapping.deadzone, 0.0);
        assert_eq!(s.mapping.trigger_threshold, 30);
        assert!(!s.mapping.rumble, "valid fields next to bad ones survive");
        assert_eq!(s.esp.len(), 1);
        assert_eq!(s.esp["gap"], 8);
        assert_eq!(s.devices.port, None);
        assert_eq!(s.devices.pad, None);
        assert_eq!(s.devices.vidpid, Some((1, 2)));
        assert_eq!(s.devices.format, None);
        assert!(s.app.auto_start_bridge && !s.app.close_to_tray);
        for needle in [
            "mapping.layout",
            "mapping.deadzone",
            "mapping.trigger_threshold",
            "esp.mode",
            "esp.speed",
            "esp.gyro",
            "esp.sniff",
            "devices.pad",
            "devices.format",
            "app.auto_start_bridge",
        ] {
            assert!(joined.contains(needle), "{needle} not in\n{joined}");
        }
        assert!(s.validate().is_ok(), "a loaded file is always valid");
    }

    #[test]
    fn a_section_of_the_wrong_type_is_ignored_with_a_warning() {
        let (s, w) = Settings::from_json_lenient(r#"{"mapping": 5, "esp": [1], "app": null}"#);
        assert_eq!(s, Settings::default());
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn sanitize_fixes_what_validate_refuses_and_reports_each_fix() {
        let mut s = Settings::default();
        s.mapping.deadzone = f64::NAN;
        s.esp.insert("gap".into(), 500);
        s.esp.insert("nope".into(), 1);
        s.esp.insert("mode".into(), 1);
        s.devices.port = Some("  ".into());
        s.version = 9;
        assert!(s.validate().is_err());
        let w = s.sanitize();
        assert_eq!(w.len(), 5, "{w:?}");
        assert!(s.validate().is_ok());
        assert_eq!(
            (
                s.mapping.deadzone,
                s.esp.len(),
                s.devices.port.clone(),
                s.version
            ),
            (0.0, 1, None, 1)
        );
        assert!(Settings::default().sanitize().is_empty());
    }

    // ------------------------------------------------------------------- --set parsing

    #[test]
    fn parse_set_accepts_every_key() {
        assert_eq!(parse_set("gap=8"), Ok(vec![(CFG_GAP, 8)]));
        assert_eq!(parse_set("mode=1"), Ok(vec![(CFG_MODE, 1)]));
        assert_eq!(parse_set("gyro=2"), Ok(vec![(CFG_GYRO, 2)]));
        assert_eq!(parse_set("sniff=1"), Ok(vec![(CFG_SNIFF, 1)]));
        assert_eq!(parse_set("reset"), Ok(vec![(CFG_RESET, 0)]));
        assert_eq!(parse_set("reset=1"), Ok(vec![(CFG_RESET, 0)]));
        assert_eq!(parse_set(" GAP = 15 "), Ok(vec![(CFG_GAP, 15)]));
        assert_eq!(
            parse_set("gap=4,mode=0"),
            Ok(vec![(CFG_GAP, 4), (CFG_MODE, 0)])
        );
    }

    #[test]
    fn parse_set_rejects_bad_input() {
        for text in [
            "gap=0", "gap=101", "mode=2", "gyro=3", "sniff=2", "gap=-1", "gap", "gap=", "gap=x",
            "speed=3", "reset=x", "", ",",
        ] {
            assert!(parse_set(text).is_err(), "{text:?} should be refused");
        }
    }

    #[test]
    fn parse_set_error_texts_match_python() {
        assert_eq!(parse_set("gap=500").unwrap_err(), "gap must be 1..100");
        assert_eq!(
            parse_set("gap=x").unwrap_err(),
            "gap needs a number, e.g. gap=1"
        );
        assert_eq!(
            parse_set("speed=3").unwrap_err(),
            "unknown key 'speed': use gap=1..100, mode=0..1, gyro=0..2, sniff=0..1 or reset"
        );
        assert_eq!(
            parse_set("reset=x").unwrap_err(),
            "reset takes no value (or a number that is ignored)"
        );
        assert_eq!(parse_set(",").unwrap_err(), "empty --set value");
    }
}
