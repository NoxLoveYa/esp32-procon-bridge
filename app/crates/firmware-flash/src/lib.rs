//! Flashes the bridge firmware to an ESP32 over its USB-serial chip, with `espflash` 4.7.0 as a
//! library (design: `docs/APP-DESIGN.md` section 8, boards: `docs/V2-DESIGN.md` section 5).
//!
//! The crate is board-aware. Each board of `boards/` (crate `procon-boards`) has its own layout:
//! bootloader and partition table offsets, the app partition, the partitions a normal flash must
//! never write. A firmware bundle is `manifest.json` (schema 2, one entry per board; schema 1 is
//! still read) plus one folder per board.
//!
//! Flow for the app:
//!
//! 1. [`EspFlasher::detect`] reads the chip (`DeviceFacts`). [`classify`] / [`select_board`] say
//!    which board fits, or why none does (the message to show). Skipped when the firmware
//!    already reported its board (INFO).
//! 2. [`FirmwareImages::from_bundled`] / [`FirmwareImages::from_path`] load and check the images
//!    of that board.
//! 3. [`FlashJob::new`] builds the [`FlashPlan`]. Any problem shows here, before the bridge
//!    releases the COM port.
//! 4. [`EspFlasher::flash`] runs the job on the `flash-worker` thread and reports
//!    [`FlashProgress`] events. It reads the chip again and refuses, before any write, a chip
//!    the board cannot run (`Board::check_device`).
//!
//! A normal flash keeps the pairing: the plan never writes a protected partition (`nvs`,
//! `phy_init`); only `erase_nvs = true` erases `nvs`.
//!
//! The `stage` example (library half: [`stage`]) builds the bundle the app embeds.

#![forbid(unsafe_code)]

pub mod detect;
pub mod error;
pub mod flasher;
pub mod images;
pub mod layout;
pub mod manifest;
pub mod partition_table;
pub mod plan;
pub mod progress;
pub mod stage;

pub use detect::{classify, facts_from_info, select_board};
pub use error::{FlashError, BOOT_HINT};
pub use flasher::{EspFlasher, FlashJob, FlashPort, FLASH_BAUD};
pub use images::{FirmwareImages, ImageSource};
pub use layout::{BoardLayout, ImageKind, DEFAULT_BOARD};
pub use manifest::{
    sha256_hex, BundleBoard, BundleSummary, FirmwareImpl, Manifest, ManifestBoard, ManifestSegment,
};
pub use plan::{FlashPlan, PlannedWrite};
pub use procon_boards::{Board, DeviceFacts, Registry, Rejection, RejectionKind, Verdict};
pub use progress::{FlashProgress, Stage};
pub use stage::{check_bundle, discover_builds, Build, BuildInfo, StageReport};
