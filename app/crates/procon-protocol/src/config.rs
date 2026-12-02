//! CONFIG key table (PROTOCOL.md 0x13). A firmware key added later is one more row; the UI renders
//! its settings from this table.

use serde::Serialize;

use crate::consts::{CFG_GAP, CFG_GYRO, CFG_MODE, CFG_SNIFF};

/// When a changed value takes effect on the ESP32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Applies {
    Immediately,
    /// Needs a new Bluetooth connection (key 0x04).
    NextConnection,
    ImmediatelyIfPossible,
}

/// One CONFIG key. Serializes for the UI (`options` as `[value, label]` pairs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ConfigKeyDef {
    pub id: u8,
    /// Name used in `Settings.esp` and `--set name=value` (the key table of `docs/PROTOCOL.md`).
    pub name: &'static str,
    pub min: u16,
    pub max: u16,
    pub label: &'static str,
    pub help: &'static str,
    /// Named values; empty = numeric.
    pub options: &'static [(u16, &'static str)],
    pub applies: Applies,
}

impl ConfigKeyDef {
    /// `value` is inside `min..=max`.
    pub const fn contains(&self, value: u16) -> bool {
        value >= self.min && value <= self.max
    }
}

pub const CONFIG_KEYS: &[ConfigKeyDef] = &[
    ConfigKeyDef {
        id: CFG_GAP,
        name: "gap",
        min: 1,
        max: 100,
        label: "Report gap",
        help: "Minimum time between reports sent to the Switch, in ms.",
        options: &[],
        applies: Applies::Immediately,
    },
    ConfigKeyDef {
        id: CFG_MODE,
        name: "mode",
        min: 0,
        max: 1,
        label: "Send mode",
        help: "Fixed cadence sends every gap; on arrival sends as soon as input arrives, limited by the gap.",
        options: &[(0, "Fixed cadence"), (1, "On arrival")],
        applies: Applies::Immediately,
    },
    ConfigKeyDef {
        id: CFG_GYRO,
        name: "gyro",
        min: 0,
        max: 2,
        label: "Gyro scaling",
        help: "Scales gyro by the time since the last report so a slow report rate keeps the turn speed.",
        options: &[(0, "Off"), (1, "Above 15 ms"), (2, "Always")],
        applies: Applies::Immediately,
    },
    ConfigKeyDef {
        id: CFG_SNIFF,
        name: "sniff",
        min: 0,
        max: 2,
        label: "Power saving",
        help: "Bluetooth sniff mode. Off: always active, lowest latency. On: accept the Switch's sniff request, saves power, adds latency. Auto (board default): saves power only when the Switch needs the air time (Bluetooth headphones, more controllers). Firmware before 0.5.1 has no Auto.",
        options: &[(0, "Off (lowest latency)"), (1, "On (power saving)"), (2, "Auto")],
        applies: Applies::NextConnection,
    },
];

/// Look a key up by its name (`gap`, `mode`, `gyro`, `sniff`).
pub fn key_by_name(name: &str) -> Option<&'static ConfigKeyDef> {
    CONFIG_KEYS.iter().find(|k| k.name == name)
}

/// Look a key up by its protocol id.
pub fn key_by_id(id: u8) -> Option<&'static ConfigKeyDef> {
    CONFIG_KEYS.iter().find(|k| k.id == id)
}
