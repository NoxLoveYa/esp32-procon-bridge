//! Flashes the bridge firmware to an ESP32 (classic) over its USB-serial chip, with `espflash`
//! 4.7.0 as a library (design: `docs/APP-DESIGN.md` section 8).
//!
//! Flow for the app:
//!
//! 1. [`FirmwareImages::from_bundled`] / [`FirmwareImages::from_path`] load and check the images.
//! 2. [`FlashJob::new`] builds the [`FlashPlan`]. Any problem shows here, before the bridge
//!    releases the COM port.
//! 3. [`EspFlasher::flash`] runs the job on the `flash-worker` thread and reports
//!    [`FlashProgress`] events.
//!
//! A normal flash keeps the pairing: the plan never writes `nvs` (0x9000..0xF000); only
//! `erase_nvs = true` erases it.

#![forbid(unsafe_code)]

pub mod error;
pub mod flasher;
pub mod images;
pub mod layout;
pub mod manifest;
pub mod partition_table;
pub mod plan;
pub mod progress;

pub use error::{FlashError, BOOT_HINT};
pub use flasher::{EspFlasher, FlashJob, FlashPort, FLASH_BAUD};
pub use images::{FirmwareImages, ImageSource};
pub use layout::ImageKind;
pub use manifest::{sha256_hex, Manifest, ManifestSegment};
pub use plan::{FlashPlan, PlannedWrite};
pub use progress::{FlashProgress, Stage};

/// The design's reference to the repo's partition table, checked in tests.
#[cfg(test)]
mod layout_tests {
    use crate::layout::*;

    /// `firmware/partitions.csv` is the source of truth for the offsets in `layout.rs`.
    #[test]
    fn layout_matches_firmware_partitions_csv() {
        let csv = include_str!("../../../../firmware/partitions.csv");
        let mut found = std::collections::HashMap::new();
        for line in csv.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split(',').map(str::trim).collect();
            let num = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap();
            found.insert(cols[0].to_string(), (num(cols[3]), num(cols[4])));
        }
        assert_eq!(found["nvs"], (NVS_OFFSET, NVS_SIZE));
        assert_eq!(found["phy_init"], (PHY_INIT_OFFSET, PHY_INIT_SIZE));
        assert_eq!(found["factory"], (APP_OFFSET, APP_MAX_SIZE));
    }

    #[test]
    fn fixed_offsets_follow_the_design() {
        assert_eq!(ImageKind::Bootloader.offset(), 0x1000);
        assert_eq!(ImageKind::PartitionTable.offset(), 0x8000);
        assert_eq!(ImageKind::App.offset(), 0x10000);
        assert_eq!(BOOTLOADER_MAX_SIZE, 0x7000);
        const { assert!(NVS.end <= PHY_INIT.start) };
        const { assert!(PHY_INIT.end <= APP_OFFSET) };
        assert_eq!(round_up_sector(0xC00), 0x1000);
        assert_eq!(round_up_sector(0x1000), 0x1000);
        assert_eq!(round_up_sector(0x1001), 0x2000);
        assert!(Region::new(0x1000, 0x1000).overlaps(Region::new(0x1FFF, 2)));
        assert!(!Region::new(0x1000, 0x1000).overlaps(Region::new(0x2000, 2)));
    }
}
