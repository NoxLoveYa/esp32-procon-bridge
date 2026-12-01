//! Fakes and builders for tests (feature `test-support`, Better Cam's pattern): a virtual clock,
//! synthetic HID report builders, and the fake HID and serial devices WP3/WP4 fill in.
//!
//! Compiled for this crate's own unit tests and for integration tests through the `test-support`
//! feature (the crate lists itself as a dev-dependency with it).

pub mod clock;
pub mod fake_hid;
pub mod fake_serial;
pub mod reports;

pub use clock::VirtualClock;
pub use reports::{CalReport, Ds4Report, DsReport};
