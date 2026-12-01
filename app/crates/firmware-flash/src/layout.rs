//! The fixed flash layout of the bridge firmware (ESP32 classic, 4 MB).
//!
//! Offsets are fixed by the ROM (bootloader at 0x1000), ESP-IDF (partition table at 0x8000) and
//! `firmware/partitions.csv` (`nvs` at 0x9000, `factory` at 0x10000). A test compares them with the
//! real `partitions.csv`, so a change there fails the build until this file follows.

/// Flash erase granularity.
pub const SECTOR: u32 = 0x1000;

/// Second-stage bootloader (ESP32 classic ROM loads it from here).
pub const BOOTLOADER_OFFSET: u32 = 0x1000;
/// Partition table.
pub const PARTITION_TABLE_OFFSET: u32 = 0x8000;
/// Room reserved for the partition table (one sector).
pub const PARTITION_TABLE_SIZE: u32 = 0x1000;
/// `nvs` partition: pairing keys and settings. A normal flash never writes it.
pub const NVS_OFFSET: u32 = 0x9000;
/// Size of the `nvs` partition.
pub const NVS_SIZE: u32 = 0x6000;
/// `phy_init` partition (RF calibration data). Never written either.
pub const PHY_INIT_OFFSET: u32 = 0xF000;
/// Size of the `phy_init` partition.
pub const PHY_INIT_SIZE: u32 = 0x1000;
/// `factory` application partition.
pub const APP_OFFSET: u32 = 0x10000;
/// Size of the `factory` partition: the largest app image.
pub const APP_MAX_SIZE: u32 = 0x18_0000;
/// Largest bootloader image: up to the partition table.
pub const BOOTLOADER_MAX_SIZE: u32 = PARTITION_TABLE_OFFSET - BOOTLOADER_OFFSET;
/// Smallest flash the layout fits in (and the one the firmware targets).
pub const MIN_FLASH_SIZE: u32 = 4 * 1024 * 1024;

/// First byte of an ESP image (bootloader and app).
pub const IMAGE_MAGIC: u8 = 0xE9;
/// First two bytes of a partition table entry.
pub const PARTITION_ENTRY_MAGIC: [u8; 2] = [0xAA, 0x50];

/// `chip` value of the manifest.
pub const MANIFEST_CHIP: &str = "esp32";
/// `flash_size` value of the manifest.
pub const MANIFEST_FLASH_SIZE: &str = "4MB";

/// The three images the firmware build produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageKind {
    /// `bootloader.bin` at 0x1000.
    Bootloader,
    /// `partitions.bin` at 0x8000.
    PartitionTable,
    /// `firmware.bin` at 0x10000.
    App,
}

impl ImageKind {
    /// All images in write order.
    pub const ALL: [ImageKind; 3] = [
        ImageKind::Bootloader,
        ImageKind::PartitionTable,
        ImageKind::App,
    ];

    /// File name in a PlatformIO build folder, the CI artifact and the manifest.
    pub const fn file(self) -> &'static str {
        match self {
            ImageKind::Bootloader => "bootloader.bin",
            ImageKind::PartitionTable => "partitions.bin",
            ImageKind::App => "firmware.bin",
        }
    }

    /// Fixed flash offset.
    pub const fn offset(self) -> u32 {
        match self {
            ImageKind::Bootloader => BOOTLOADER_OFFSET,
            ImageKind::PartitionTable => PARTITION_TABLE_OFFSET,
            ImageKind::App => APP_OFFSET,
        }
    }

    /// Largest image of this kind (its region).
    pub const fn max_len(self) -> u32 {
        match self {
            ImageKind::Bootloader => BOOTLOADER_MAX_SIZE,
            ImageKind::PartitionTable => PARTITION_TABLE_SIZE,
            ImageKind::App => APP_MAX_SIZE,
        }
    }

    /// Kind for a file name of the manifest.
    pub fn from_file(name: &str) -> Option<ImageKind> {
        ImageKind::ALL.into_iter().find(|k| k.file() == name)
    }
}

/// A half-open flash range `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// First byte.
    pub start: u32,
    /// One past the last byte.
    pub end: u32,
}

impl Region {
    /// Range from an offset and a length.
    pub const fn new(offset: u32, len: u32) -> Region {
        Region {
            start: offset,
            end: offset + len,
        }
    }

    /// True when the two ranges share at least one byte.
    pub const fn overlaps(self, other: Region) -> bool {
        self.start < other.end && other.start < self.end
    }
}

/// The `nvs` range.
pub const NVS: Region = Region::new(NVS_OFFSET, NVS_SIZE);
/// The `phy_init` range.
pub const PHY_INIT: Region = Region::new(PHY_INIT_OFFSET, PHY_INIT_SIZE);

/// Round up to a whole sector.
pub const fn round_up_sector(len: u32) -> u32 {
    len.div_ceil(SECTOR) * SECTOR
}
