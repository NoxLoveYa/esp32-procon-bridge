//! The `board.toml` schema, version 1 (`docs/BOARDS.md`, field reference).
//!
//! Every table rejects unknown fields. Values that need a sentence of their own when wrong
//! (`chip.family`, `flash.method`, `firmware.crate`) stay strings here and are checked by
//! [`crate::validate`].

use std::fmt;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

use crate::partitions::Partition;

/// The only schema version this crate reads.
pub const SCHEMA_VERSION: u32 = 1;

/// How far a board is: `planned` boards are validated but never built or offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Built in CI, offered by the app, hardware tested.
    Supported,
    /// Built and offered, not fully tested.
    Experimental,
    /// Not built, not offered.
    Planned,
}

/// A flash size in bytes, written `"4MB"` in TOML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FlashSize(u32);

const FLASH_SIZES: [(&str, u32); 10] = [
    ("256KB", 256 * 1024),
    ("512KB", 512 * 1024),
    ("1MB", 1 << 20),
    ("2MB", 2 << 20),
    ("4MB", 4 << 20),
    ("8MB", 8 << 20),
    ("16MB", 16 << 20),
    ("32MB", 32 << 20),
    ("64MB", 64 << 20),
    ("128MB", 128 << 20),
];

impl FlashSize {
    /// Parse `"4MB"` (case-insensitive).
    pub fn parse(text: &str) -> Option<FlashSize> {
        FLASH_SIZES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(text.trim()))
            .map(|&(_, bytes)| FlashSize(bytes))
    }

    /// The size for a byte count, when it is a standard flash size.
    pub fn from_bytes(bytes: u32) -> Option<FlashSize> {
        FLASH_SIZES
            .iter()
            .find(|&&(_, b)| b == bytes)
            .map(|&(_, b)| FlashSize(b))
    }

    /// Size in bytes.
    pub const fn bytes(self) -> u32 {
        self.0
    }
}

impl fmt::Display for FlashSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match FLASH_SIZES.iter().find(|&&(_, b)| b == self.0) {
            Some((name, _)) => f.write_str(name),
            None => write!(f, "{} bytes", self.0),
        }
    }
}

impl<'de> Deserialize<'de> for FlashSize {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        FlashSize::parse(&text).ok_or_else(|| {
            de::Error::custom(format!(
                "flash size {text:?} is not one of {}",
                FLASH_SIZES.map(|(n, _)| n).join(", ")
            ))
        })
    }
}

impl Serialize for FlashSize {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// SPI flash mode written in the image header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FlashMode {
    /// Quad I/O.
    Qio,
    /// Quad output.
    Qout,
    /// Dual I/O.
    Dio,
    /// Dual output.
    Dout,
}

/// SPI flash clock written in the image header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum FlashFreq {
    /// 20 MHz.
    #[serde(rename = "20MHz")]
    Mhz20,
    /// 26 MHz.
    #[serde(rename = "26MHz")]
    Mhz26,
    /// 40 MHz.
    #[serde(rename = "40MHz")]
    Mhz40,
    /// 80 MHz.
    #[serde(rename = "80MHz")]
    Mhz80,
}

/// How the USB-UART chip resets the board into the bootloader.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum ResetMode {
    /// espflash's default DTR/RTS sequence works.
    #[default]
    #[serde(rename = "dtr-rts")]
    DtrRts,
}

/// `[chip]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Chip {
    /// espflash chip name (`esp32`).
    pub family: String,
    /// CPU cores of the chip.
    pub cores: u8,
    /// Oldest chip revision tested (`"1.0"`). Information only.
    pub min_revision: String,
    /// The chip has Bluetooth Classic. The project requires it: CI rejects `false`.
    pub bt_classic: bool,
}

/// `[flash]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Flash {
    /// How the app writes the images (`espflash`).
    pub method: String,
    /// Smallest flash the board ships with.
    pub min_size: FlashSize,
    /// SPI mode of the image header.
    pub mode: FlashMode,
    /// SPI clock of the image header.
    pub freq: FlashFreq,
    /// Serial speed while flashing.
    pub baud: u32,
    /// Where the second-stage bootloader goes.
    pub bootloader_offset: u32,
    /// Where the partition table goes.
    pub partition_table_offset: u32,
    /// Partition table CSV, relative to the board folder.
    pub partitions: String,
    /// Name of the application partition the image goes to.
    pub app_partition: String,
    /// Partitions a normal flash must never write.
    pub protect: Vec<String>,
}

/// One USB-UART bridge chip seen on boards of this kind.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UsbBridge {
    /// USB vendor id.
    pub vid: u16,
    /// USB product id.
    pub pid: u16,
    /// Chip name for messages (`CP210x`).
    pub name: String,
}

/// `[usb]`: hints only, these bridges are on many boards.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Usb {
    /// Known bridges.
    pub bridges: Vec<UsbBridge>,
    /// Reset sequence.
    #[serde(default)]
    pub reset: ResetMode,
}

/// `[link]`: the serial link of `docs/PROTOCOL.md`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    /// UART peripheral number.
    pub uart: u8,
    /// GPIO of the chip's TX.
    pub tx_pin: u8,
    /// GPIO of the chip's RX.
    pub rx_pin: u8,
    /// Link speed.
    pub baud: u32,
}

/// `[firmware]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Firmware {
    /// The platform crate that builds this board (`procon-firmware`).
    #[serde(rename = "crate")]
    pub crate_name: String,
    /// Cargo features for this board.
    pub features: Vec<String>,
    /// CI builds this board.
    pub build: bool,
}

/// `pins.status_led`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLed {
    /// GPIO number.
    pub gpio: u8,
    /// The LED lights when the pin is high.
    pub active_high: bool,
}

/// `[pins]`: optional.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pins {
    /// Status LED, left out until verified on the board.
    #[serde(default)]
    pub status_led: Option<StatusLed>,
    /// BOOT button GPIO.
    #[serde(default)]
    pub boot_button: Option<u8>,
}

/// `[notes]`: optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Notes {
    /// Free text for people (what boards it covers, what was tested).
    #[serde(default)]
    pub text: String,
}

/// A parsed board definition. Build one with [`Board::parse`] or [`Board::load`]; both validate it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Board {
    /// Schema version, 1.
    pub schema: u32,
    /// Board id, equal to the folder name.
    pub id: String,
    /// Display name.
    pub name: String,
    /// How far the board is.
    pub status: Status,
    /// Other names people know the board by.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// GitHub handles of the people who can test it.
    #[serde(default)]
    pub maintainers: Vec<String>,
    /// Chip.
    pub chip: Chip,
    /// Flash layout and method.
    pub flash: Flash,
    /// USB bridges.
    pub usb: Usb,
    /// Serial link.
    pub link: Link,
    /// Firmware build.
    pub firmware: Firmware,
    /// Optional pins.
    #[serde(default)]
    pub pins: Pins,
    /// Optional notes.
    #[serde(default)]
    pub notes: Notes,
    /// The parsed `flash.partitions` file (filled in by validation, not part of `board.toml`).
    #[serde(skip)]
    pub partitions: Vec<Partition>,
}
