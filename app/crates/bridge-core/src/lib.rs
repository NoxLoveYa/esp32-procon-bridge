//! Procon Bridge core: everything between the HID pad and the serial link to the ESP32, as a library
//! with no Tauri types. The design is `docs/APP-DESIGN.md`; the frozen golden fixtures in `tests/golden/`
//! pin the numeric behaviour.
//!
//! Layout:
//! - pure logic (WP2): [`parse`], [`convert`], [`imu`], [`rumble`], [`stats`], [`settings`], and the
//!   shared hand-off types in [`io`];
//! - input path (WP3): `hid`, `pump`, `telemetry`, `sys`, `testkit::fake_hid`;
//! - link, supervisor and app API (WP4): `link`, `rx`, `discovery`, `hotplug`, `supervisor`, `pairing`,
//!   [`state`] (the API's data types), `testkit::fake_serial`. The shell holds a [`Bridge`], sends it
//!   [`Command`]s and gets [`BridgeEvent`]s through a sink.
//!
//! Hot-path rules (design section 4.3) apply to `pump` and `rx`: no allocation after setup, no lock shared
//! with the supervisor or UI, no logging per report. Unsafe code is denied crate-wide; only `link::win`,
//! `hotplug` (Windows) and `sys::win` allow it.

#![deny(unsafe_code)]

pub mod board;
pub mod convert;
pub mod discovery;
pub mod hid;
pub mod hotplug;
pub mod imu;
pub mod io;
pub mod link;
pub mod pairing;
pub mod parse;
pub mod pump;
pub mod rumble;
pub mod rx;
pub mod settings;
pub mod state;
pub mod stats;
pub mod supervisor;
pub mod sys;
pub mod telemetry;
pub mod touch;

#[cfg(any(test, feature = "test-support"))]
pub mod testkit;

pub use convert::{ConvSettings, Converter, Layout};
pub use imu::{ImuClock, ImuConverter, ImuResampler, NEUTRAL_IMU};
pub use io::{Clock, FrameWriter, HidPort, LinkLost, PadLost};
pub use parse::{Format, ImuCalibration, PadState};
pub use settings::Settings;
pub use state::{BridgeEvent, BridgeState, Command, FlashJob, FlashProgress, FlashRunner, Phase};
pub use supervisor::{Bridge, BridgeOptions};
pub use touch::{TouchCfg, TouchLive};
