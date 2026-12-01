//! The flash plan: exactly which bytes go to which offsets, and which ranges are erased.
//!
//! The plan is built and checked before any port is opened. The checks run again right before
//! writing. The rule that matters most: a plan never writes a protected partition of the board
//! (`nvs` and `phy_init` for `esp32-devkit`), because `nvs` is where the Switch pairing keys and
//! the CONFIG values live. Only an explicit "erase pairing and settings" request erases `nvs`,
//! as its own step.

use std::fmt;

use crate::error::FlashError;
use crate::images::FirmwareImages;
use crate::layout::{round_up_sector, BoardLayout, ImageKind, Region, SECTOR};
use crate::manifest::{sha256_hex, FirmwareImpl};

/// One image at its offset, ready for `write_bins_to_flash`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedWrite {
    /// Which image this is.
    pub kind: ImageKind,
    /// Flash offset (always the board's offset for a valid plan).
    pub offset: u32,
    /// Image bytes, padded with 0xFF to a multiple of 4.
    pub data: Vec<u8>,
    /// SHA-256 of the image before padding.
    pub sha256: String,
}

impl PlannedWrite {
    fn new(kind: ImageKind, offset: u32, image: &[u8]) -> PlannedWrite {
        let mut data = image.to_vec();
        data.resize(data.len().div_ceil(4) * 4, 0xFF);
        PlannedWrite {
            kind,
            offset,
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
    /// The board the images are for; its layout rules the plan.
    pub layout: BoardLayout,
    /// Images in write order.
    pub writes: Vec<PlannedWrite>,
    /// Erase `nvs` first (forget the pairing and the settings).
    pub erase_nvs: bool,
    /// Firmware version when known.
    pub version: Option<String>,
    /// C or Rust firmware when known.
    pub implementation: FirmwareImpl,
    /// Where the images came from, for the printout.
    pub source: &'static str,
}

impl FlashPlan {
    /// Build and check the plan for a set of images.
    pub fn build(images: &FirmwareImages, erase_nvs: bool) -> Result<FlashPlan, FlashError> {
        let layout = images.layout().clone();
        let plan = FlashPlan {
            writes: ImageKind::ALL
                .into_iter()
                .map(|kind| PlannedWrite::new(kind, layout.offset(kind), images.data(kind)))
                .collect(),
            layout,
            erase_nvs,
            version: images.version().map(str::to_owned),
            implementation: images.implementation(),
            source: images.source().label(),
        };
        plan.validate()?;
        Ok(plan)
    }

    /// Id of the board the plan is for.
    pub fn board_id(&self) -> &str {
        self.layout.id()
    }

    /// The `nvs` erase of an "erase pairing and settings" job, if requested.
    pub fn erase_regions(&self) -> Vec<Region> {
        if self.erase_nvs {
            vec![self.layout.nvs()]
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
        let layout = &self.layout;

        // 1. A protected partition is never written, whatever the offsets say.
        for w in &self.writes {
            let erase = w.erase_region();
            for (name, region) in layout.protected() {
                if erase.overlaps(*region) {
                    let what = if name == layout.nvs_name() {
                        format!("the pairing and settings area {name}")
                    } else {
                        format!("the protected partition {name}")
                    };
                    return bad(format!(
                        "{} would write {:#x}..{:#x}, which overlaps {what} {:#x}..{:#x}",
                        w.name(),
                        erase.start,
                        erase.end,
                        region.start,
                        region.end
                    ));
                }
            }
        }

        // 2. Each image sits at the board's offset, inside its own region, with data.
        for w in &self.writes {
            let expected = layout.offset(w.kind);
            if w.offset != expected || !w.offset.is_multiple_of(SECTOR) {
                return bad(format!(
                    "{} is at {:#x}, the layout of board {:?} fixes it at {expected:#x}",
                    w.name(),
                    w.offset,
                    layout.id()
                ));
            }
            if w.is_empty() {
                return bad(format!("{} is empty", w.name()));
            }
            if w.erase_region().end > expected + round_up_sector(layout.max_len(w.kind)) {
                return bad(format!(
                    "{} is {} bytes, more than its region holds ({})",
                    w.name(),
                    w.len(),
                    layout.max_len(w.kind)
                ));
            }
        }

        // 3. All three images, once each, ascending, no overlap, inside the board's flash.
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
            if erase.end > layout.min_flash() {
                return bad(format!(
                    "{} ends past the {} flash of board {:?}",
                    w.name(),
                    layout.board().flash.min_size,
                    layout.id()
                ));
            }
            previous_end = erase.end;
        }
        Ok(())
    }
}

impl fmt::Display for FlashPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let version = self.version.as_deref().unwrap_or("unknown version");
        let implementation = match self.implementation {
            FirmwareImpl::Unknown => String::new(),
            known => format!(" ({})", known.label()),
        };
        writeln!(
            f,
            "Flash plan: {} firmware, {version}{implementation}, board {}",
            self.source,
            self.layout.id()
        )?;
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
        let nvs = self.layout.nvs();
        if self.erase_nvs {
            writeln!(
                f,
                "  erase nvs: {:#x}..{:#x}  (pairing and settings are FORGOTTEN)",
                nvs.start, nvs.end
            )?;
        } else {
            writeln!(
                f,
                "  nvs kept: {:#x}..{:#x}, never written (the pairing survives)",
                nvs.start, nvs.end
            )?;
        }
        for (name, region) in self.layout.protected() {
            if *name != self.layout.nvs_name() {
                writeln!(
                    f,
                    "  {name} kept: {:#x}..{:#x}, never written",
                    region.start, region.end
                )?;
            }
        }
        write!(
            f,
            "  total {} bytes; chip {}, flash >= {}, verify on, unchanged segments skipped",
            self.total_bytes(),
            self.layout.chip(),
            self.layout.board().flash.min_size
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::tests::{good_app, good_bootloader, good_images, good_partitions};
    use crate::images::FirmwareImages;
    use crate::layout::DEFAULT_BOARD;

    const BOOTLOADER_OFFSET: u32 = 0x1000;
    const PARTITION_TABLE_OFFSET: u32 = 0x8000;
    const APP_OFFSET: u32 = 0x10000;
    const APP_MAX_SIZE: u32 = 0x18_0000;
    const NVS_OFFSET: u32 = 0x9000;

    fn nvs() -> Region {
        Region::new(0x9000, 0x6000)
    }

    fn phy_init() -> Region {
        Region::new(0xF000, 0x1000)
    }

    fn merged_with_app(len: usize) -> FirmwareImages {
        let mut m = vec![0xFFu8; 0x10000 + len];
        let b = good_bootloader();
        m[0x1000..0x1000 + b.len()].copy_from_slice(&b);
        let p = good_partitions();
        m[0x8000..0x8000 + p.len()].copy_from_slice(&p);
        m[0x10000..].copy_from_slice(&good_app(len));
        FirmwareImages::from_merged(&m, DEFAULT_BOARD).unwrap()
    }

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
        assert_eq!(plan.board_id(), "esp32-devkit");
    }

    #[test]
    fn a_normal_plan_never_touches_nvs() {
        let plan = FlashPlan::build(&good_images(), false).unwrap();
        for w in &plan.writes {
            assert!(!w.erase_region().overlaps(nvs()), "{} hits nvs", w.name());
            assert!(
                !w.erase_region().overlaps(phy_init()),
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
        let plan = FlashPlan::build(&merged_with_app(APP_MAX_SIZE as usize), false).unwrap();
        assert_eq!(plan.writes[0].erase_region(), Region::new(0x1000, 0x7000));
        assert_eq!(plan.writes[2].erase_region().end, 0x19_0000);
        assert!(plan
            .writes
            .iter()
            .all(|w| !w.erase_region().overlaps(nvs())));
    }

    #[test]
    fn erase_nvs_is_a_separate_explicit_step() {
        let plan = FlashPlan::build(&good_images(), true).unwrap();
        assert_eq!(plan.erase_regions(), vec![nvs()]);
        // writes still avoid it
        assert!(plan
            .writes
            .iter()
            .all(|w| !w.erase_region().overlaps(nvs())));
    }

    #[test]
    fn data_is_padded_to_four_bytes_without_changing_the_hash() {
        let plan = FlashPlan::build(&merged_with_app(4099), false).unwrap();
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
        let err = plan.validate().unwrap_err();
        assert!(
            err.to_string().contains("protected partition phy_init"),
            "{err}"
        );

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
    fn printout_states_what_happens_to_nvs_and_names_the_board() {
        let keep = FlashPlan::build(&good_images(), false).unwrap().to_string();
        assert!(keep.contains("nvs kept: 0x9000..0xf000"), "{keep}");
        assert!(keep.contains("phy_init kept: 0xf000..0x10000"), "{keep}");
        assert!(keep.contains("board esp32-devkit"), "{keep}");
        assert!(keep.contains("chip esp32, flash >= 4MB"), "{keep}");
        assert!(
            keep.contains("0x00001000")
                && keep.contains("0x00008000")
                && keep.contains("0x00010000")
        );
        let erase = FlashPlan::build(&good_images(), true).unwrap().to_string();
        assert!(erase.contains("FORGOTTEN"), "{erase}");
    }
}
