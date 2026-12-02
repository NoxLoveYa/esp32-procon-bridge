//! Fakes and a simulation for the whole core (feature `testkit`, docs/V2-DESIGN.md 3.12.3):
//!
//! - [`FakeClock`]: the virtual time;
//! - [`FakeHost`]: the PC side of the serial link, records every frame;
//! - [`FakeStack`]: the Bluetooth stack, records every call, can refuse sends, report BUSY, drop links;
//! - [`FakeSwitch`]: the handshake of a Switch 2 in the order measured on one;
//! - [`FakePlatform`]: all of them behind the [`hal`](crate::hal) traits, so `Bridge<FakePlatform>` runs;
//! - [`Sim`]: the scheduler that plays the firmware's tasks and timer on a virtual clock.
//!
//! The scenarios S01..S15 live in `tests/sim.rs`.

mod platform;
mod sim;
mod switch;

pub use platform::{
    Call, ConnectPlan, Ctx, FakeClock, FakeHost, FakePlatform, FakeStack, FakeStore, Frame,
    OwnedHid, Pending, Probe, Rec,
};
pub use sim::{auto_config, standby_config, test_config, Sim, SimOpts, OWN_ADDR, SWITCH_ADDR};
pub use switch::{FakeSwitch, IDLE_RUMBLE};
