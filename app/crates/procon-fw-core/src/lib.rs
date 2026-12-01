//! Firmware rules of the ESP32 Switch Pro Controller bridge (docs/V2-DESIGN.md D5, section 3).
//!
//! `no_std`, no allocation, no `unsafe`. Everything here is a port of a pure module of the C
//! firmware (removed in 0.4.0; the last commit that has it is `d7ca66d`, for example
//! `git show d7ca66d:firmware/src/pace.c`) and is host-tested: the Unity cases of the C suites are
//! ported 1:1 (`UNITY_MAP.md`, `tests/unity_tests.txt`), and `tests/c_frozen.rs` replays the stored
//! output of the C modules (`tests/golden/c_parity_*.json`) against these.
//!
//! | Module | C source | What |
//! |---|---|---|
//! | [`time`] | `uint32_t` clocks | wrapping `Us32` / `Ms32` |
//! | [`tunables`] | `config.h` | every build-time tunable, with ranges and defaults |
//! | [`rtcfg`] | `rt_config.c` | CONFIG (0x13) keys: ranges, apply, sanitize |
//! | [`settings`] | `settings.c` | the live settings (atomics), the saved mask, the NVS policy |
//! | [`spi_image`] | `spi_image.c` | the virtual SPI flash of subcommand 0x10 |
//! | [`report`] | `pro_report.c` | 0x30 / 0x21 reports, subcommand replies |
//! | [`stats`] | `bridge_stats.c` | STATS counters, send-call queue |
//! | [`watch`] | `link_watch.c` | the stuck-link watchdog |
//! | [`pace`] | `pace.c` | the send-pacing rules: gap, keep-alive, fixed tick, hold, back-off, arrival alignment |
//! | [`identity`] | `bt_hid.c`, `config.h` | HID descriptor, SDP strings, BD address policy |
//! | [`log`] | `link.c`, `main.c`, `bt_hid.c` | `LineBuf<120>` and the exact LOG texts |
//! | [`info`] | new (protocol revision 2) | the firmware's INFO frame |
//!
//! | [`hal`] | `bt_hid.c`, `link.c`, `settings.c` | the traits a platform implements: clock, serial link, NVS, HID device, stack quirks, system |
//! | [`bridge`] | `bt_hid.c` | the firmware state machine: connect, pairing, forget, sleep and wake, reconnect, BUSY restart, sniff policy, the watchdog, the send loop, STATS and STATUS |
//! | `testkit` (feature) | - | fakes and a deterministic simulation of the whole core (`tests/sim.rs`) |

#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(test, feature = "testkit"))]
#[macro_use]
extern crate std;

pub mod bridge;
pub mod hal;
pub mod identity;
pub mod info;
pub mod log;
pub mod pace;
pub mod report;
pub mod rtcfg;
pub mod settings;
pub mod spi_image;
pub mod stats;
#[cfg(feature = "testkit")]
pub mod testkit;
pub mod time;
pub mod tunables;
pub mod watch;

pub use procon_protocol as protocol;
