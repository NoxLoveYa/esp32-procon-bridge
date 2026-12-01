//! The flash plan: exactly which bytes go to which offsets, and which ranges are erased.
//!
//! The plan is built and checked before any port is opened. The checks run again right before
//! writing. The rule that matters most: a plan never writes the `nvs` range (0x9000..0xF000),
//! because that is where the Switch pairing keys and the CONFIG values live. Only an explicit
//! "erase pairing and settings" request erases it, as its own step.

use std::fmt;

use crate::error::FlashError;
use crate::images::FirmwareImages;
use crate::layout::{
    round_up_sector, ImageKind, Region, MIN_FLASH_SIZE, NVS, NVS_OFFSET, NVS_SIZE, PHY_INIT, SECTOR,
};
use crate::manifest::sha256_hex;

/// One image at its offset, ready for `write_bins_to_flash`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedWrite {
    /// Which image this is.
    pub kind: ImageKind,
    /// Flash offset (always `kind.offset()` for a valid plan).
    pub offset: u32,
    /// Image bytes, padded with 0xFF to a multiple of 4.
    pub data: Vec<u8>,
    /// SHA-256 of the image before padding.
    pub sha256: String,
}

impl PlannedWrite {
    fn new(kind: ImageKind, image: &[u8]) -> PlannedWrite {
        let mut data = image.to_vec();
        data.resize(data.len().div_ceil(4) * 4, 0xFF);
        PlannedWrite {
            kind,
            offset: kind.offset(),
            data,
            sha256: sha256_hex(image),
        }
    }

    /// File name, for progress and messages.
    pub fn name(&self) -> &'static str {
        self.kind.file()
    }

    /// Bytes written.
    pub fn len(&self) -> u32 {
        self.data.len() as u32
    }

    /// True for an empty image (a valid plan has none).
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// The flash range the write erases: its length rounded up to whole sectors.
    pub fn erase_region(&self) -> Region {
        Region::new(self.offset, round_up_sector(self.len()))
    }
}

/// What a flash job will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashPlan {
    /// Images in write order.
    pub writes: Vec<PlannedWrite>,
    /// Erase `nvs` first (forget the pairing and the settings).
    pub erase_nvs: bool,
    /// Firmware version when known.
    pub version: Option<String>,
    /// Where the images came from, for the printout.
    pub source: &'static str,
}

impl FlashPlan {
    /// Build and check the plan for a set of images.
    pub fn build(images: &FirmwareImages, erase_nvs: bool) -> Result<FlashPlan, FlashError> {
        let plan = FlashPlan {
            writes: ImageKind::ALL
                .into_iter()
                .map(|kind| PlannedWrite::new(kind, images.data(kind)))
                .collect(),
            erase_nvs,
            version: images.version().map(str::to_owned),
            source: images.source().label(),
        };
        plan.validate()?;
        Ok(plan)
    }

    /// The `nvs` erase of an "erase pairing and settings" job, if requested.
    pub fn erase_regions(&self) -> Vec<Region> {
        if self.erase_nvs {
            vec![NVS]
        } else {
            Vec::new()
        }
    }

    /// Total bytes the writes send.
    pub fn total_bytes(&self) -> u64 {
        self.writes.iter().map(|w| u64::from(w.len())).sum()
    }

    /// Rules every plan must keep, whoever built it.
    pub fn validate(&self) -> Result<(), FlashError> {
        let bad = |msg: String| Err(FlashError::Plan(msg));

        // 1. The NVS range is never written, whatever the offsets say.
        for w in &self.writes {
            let erase = w.erase_region();
            if erase.overlaps(NVS) {
                return bad(format!(
                    "{} would write {:#x}..{:#x}, which overlaps the pairing and settings area \
                     {:#x}..{:#x}",
                    w.name(),
                    erase.start,
                    erase.end,
                    NVS.start,
                    NVS.end
                ));
            }
            if erase.overlaps(PHY_INIT) {
                return bad(format!(
                    "{} would write {:#x}..{:#x}, which overlaps phy_init",
                    w.name(),
                    erase.start,
                    erase.end
                ));
            }
        }

        // 2. Each image sits at its fixed offset, inside its own region, with data.
        for w in &self.writes {
            if w.offset != w.kind.offset() || w.offset % SECTOR != 0 {
                return bad(format!(
                    "{} is at {:#x}, the layout fixes it at {:#x}",
                    w.name(),
                    w.offset,
                    w.kind.offset()
                ));
            }
            if w.is_empty() {
                return bad(format!("{} is empty", w.name()));
            }
            if w.erase_region().end > w.kind.offset() + round_up_sector(w.kind.max_len()) {
                return bad(format!(
                    "{} is {} bytes, more than its region holds ({})",
                    w.name(),
                    w.len(),
                    w.kind.max_len()
                ));
            }
        }

        // 3. All three images, once each, ascending, no overlap, inside 4 MB.
        let kinds: Vec<ImageKind> = self.writes.iter().map(|w| w.kind).collect();
        if kinds != ImageKind::ALL {
            return bad("the plan must write the bootloader, the partition table and the app, in that order".into());
        }
        let mut previous_end = 0u32;
        for w in &self.writes {
            let erase = w.erase_region();
            if erase.start < previous_end {
                return bad(format!("{} overlaps the previous image", w.name()));
            }
            if erase.end > MIN_FLASH_SIZE {
                return bad(format!("{} ends past the 4 MB flash", w.name()));
            }
            previous_end = erase.end;
        }
        Ok(())
    }
}

impl fmt::Display for FlashPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let version = self.version.as_deref().unwrap_or("unknown version");
        writeln!(f, "Flash plan: {} firmware, {version}", self.source)?;
        for w in &self.writes {
            let erase = w.erase_region();
            writeln!(
                f,
                "  write {:<15} at {:#010x}  {:>7} bytes  erases {:#x}..{:#x}  sha256 {}",
                w.name(),
                w.offset,
                w.len(),
                erase.start,
                erase.end,
                &w.sha256[..16]
            )?;
        }
        if self.erase_nvs {
            writeln!(
                f,
                "  erase nvs: {NVS_OFFSET:#x}..{:#x}  (pairing and settings are FORGOTTEN)",
                NVS_OFFSET + NVS_SIZE
            )?;
        } else {
            writeln!(
                f,
                "  nvs {NVS_OFFSET:#x}..{:#x}: kept, never written (the pairing survives)",
                NVS_OFFSET + NVS_SIZE
            )?;
        }
        write!(
            f,
            "  total {} bytes; chip esp32, flash >= 4 MB, verify on, unchanged segments skipped",
            self.total_bytes()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::tests::{good_app, good_bootloader, good_images, good_partitions};
    use crate::images::FirmwareImages;
    use crate::layout::{APP_MAX_SIZE, APP_OFFSET, BOOTLOADER_OFFSET, PARTITION_TABLE_OFFSET};

    #[test]
    fn builds_three_writes_at_the_fixed_offsets() {
        let plan = FlashPlan::build(&good_images(), false).unwrap();
        let at: Vec<(u32, &str)> = plan.writes.iter().map(|w| (w.offset, w.name())).collect();
        assert_eq!(
            at,
            vec![
                (BOOTLOADER_OFFSET, "bootloader.bin"),
                (PARTITION_TABLE_OFFSET, "partitions.bin"),
                (APP_OFFSET, "firmware.bin"),
            ]
        );
        assert!(plan.erase_regions().is_empty());
        assert_eq!(plan.version.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn a_normal_plan_never_touches_nvs() {
        let plan = FlashPlan::build(&good_images(), false).unwrap();
        for w in &plan.writes {
            assert!(!w.erase_region().overlaps(NVS), "{} hits nvs", w.name());
            assert!(
                !w.erase_region().overlaps(PHY_INIT),
                "{} hits phy_init",
                w.name()
            );
        }
        // The partition table (0xC00 bytes) erases exactly one sector and stops at NVS.
        let table = &plan.writes[1];
        assert_eq!(table.erase_region().end, NVS_OFFSET);
    }

    #[test]
    fn full_size_images_still_clear_nvs() {
        let images = FirmwareImages::from_merged(&{
            let mut m = vec![0xFFu8; 0x10000 + APP_MAX_SIZE as usize];
            let b = good_bootloader();
            m[0x1000..0x1000 + b.len()].copy_from_slice(&b);
            let p = good_partitions();
            m[0x8000..0x8000 + p.len()].copy_from_slice(&p);
            m[0x10000..].copy_from_slice(&good_app(APP_MAX_SIZE as usize));
            m
        })
        .unwrap();
        let plan = FlashPlan::build(&images, false).unwrap();
        assert_eq!(plan.writes[0].erase_region(), Region::new(0x1000, 0x7000));
        assert_eq!(plan.writes[2].erase_region().end, 0x19_0000);
        assert!(plan.writes.iter().all(|w| !w.erase_region().overlaps(NVS)));
    }

    #[test]
    fn erase_nvs_is_a_separate_explicit_step() {
        let plan = FlashPlan::build(&good_images(), true).unwrap();
        assert_eq!(plan.erase_regions(), vec![NVS]);
        // writes still avoid it
        assert!(plan.writes.iter().all(|w| !w.erase_region().overlaps(NVS)));
    }

    #[test]
    fn data_is_padded_to_four_bytes_without_changing_the_hash() {
        let images = FirmwareImages::from_merged(&{
            let mut m = vec![0xFFu8; 0x10000 + 4099];
            let b = good_bootloader();
            m[0x1000..0x1000 + b.len()].copy_from_slice(&b);
            let p = good_partitions();
            m[0x8000..0x8000 + p.len()].copy_from_slice(&p);
            m[0x10000..].copy_from_slice(&good_app(4099));
            m
        })
        .unwrap();
        let plan = FlashPlan::build(&images, false).unwrap();
        let app = &plan.writes[2];
        assert_eq!(app.data.len(), 4100);
        assert_eq!(*app.data.last().unwrap(), 0xFF);
        assert_eq!(app.sha256, sha256_hex(&good_app(4099)));
    }

    #[test]
    fn validate_refuses_any_write_that_reaches_nvs() {
        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        // an app that was moved onto NVS
        plan.writes[2].offset = NVS_OFFSET;
        let err = plan.validate().unwrap_err();
        assert_eq!(err.kind(), "plan");
        assert!(err.to_string().contains("pairing and settings"), "{err}");

        // a partition table that grew into NVS
        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[1].data = vec![0xAA; 0x1001];
        assert!(plan
            .validate()
            .unwrap_err()
            .to_string()
            .contains("pairing and settings"));

        // a bootloader that runs over the table and NVS
        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[0].data = vec![0xE9; 0x9000];
        assert!(plan.validate().is_err());
    }

    #[test]
    fn validate_refuses_phy_init_misplaced_and_missing_images() {
        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[2].offset = 0xF000;
        assert!(plan.validate().is_err());

        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[2].offset = 0x20000;
        assert!(plan.validate().is_err());

        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes.pop();
        assert!(plan.validate().is_err());

        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[2].data.clear();
        assert!(plan.validate().is_err());

        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[2].data = vec![0xE9; APP_MAX_SIZE as usize + 4];
        assert!(plan.validate().is_err());
    }

    #[test]
    fn printout_states_what_happens_to_nvs() {
        let keep = FlashPlan::build(&good_images(), false).unwrap().to_string();
        assert!(keep.contains("kept, never written"), "{keep}");
        assert!(
            keep.contains("0x00001000")
                && keep.contains("0x00008000")
                && keep.contains("0x00010000")
        );
        let erase = FlashPlan::build(&good_images(), true).unwrap().to_string();
        assert!(erase.contains("FORGOTTEN"), "{erase}");
    }
}
