//! The flash layout of one board, from its `boards/<id>/board.toml` and `partitions.csv`
//! (`procon-boards`). Nothing about offsets is fixed in this crate any more: bootloader, partition
//! table, app partition and the protected partitions (`nvs`, `phy_init`) are the board's.
//!
//! For `esp32-devkit` the layout is the one the app always had: bootloader at 0x1000, table at
//! 0x8000, `nvs` 0x9000 (size 0x6000), `phy_init` 0xF000, `factory` at 0x10000 (size 0x180000),
//! 4 MB. A test pins those numbers.

pub use procon_boards::Region;
use procon_boards::{Board, Registry};

use crate::error::FlashError;

/// Flash erase granularity.
pub const SECTOR: u32 = 0x1000;

/// First byte of an ESP image (bootloader and app).
pub const IMAGE_MAGIC: u8 = 0xE9;
/// First two bytes of a partition table entry.
pub const PARTITION_ENTRY_MAGIC: [u8; 2] = [0xAA, 0x50];

/// The board of everything before the board framework: the only one a manifest of schema 1 can
/// mean, and the default of the "Flash from file" path while the app has no board choice.
pub const DEFAULT_BOARD: &str = "esp32-devkit";

/// The three images a firmware build produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageKind {
    /// `bootloader.bin` at the board's bootloader offset.
    Bootloader,
    /// `partitions.bin` at the board's partition table offset.
    PartitionTable,
    /// `firmware.bin` at the board's app partition.
    App,
}

impl ImageKind {
    /// All images in write order.
    pub const ALL: [ImageKind; 3] = [
        ImageKind::Bootloader,
        ImageKind::PartitionTable,
        ImageKind::App,
    ];

    /// File name in a build folder, the CI artifact and the manifest.
    pub const fn file(self) -> &'static str {
        match self {
            ImageKind::Bootloader => "bootloader.bin",
            ImageKind::PartitionTable => "partitions.bin",
            ImageKind::App => "firmware.bin",
        }
    }

    /// Kind for a bare file name (no folder).
    pub fn from_file(name: &str) -> Option<ImageKind> {
        ImageKind::ALL.into_iter().find(|k| k.file() == name)
    }
}

/// Round up to a whole sector.
pub const fn round_up_sector(len: u32) -> u32 {
    len.div_ceil(SECTOR) * SECTOR
}

/// Where one board keeps its images and what a normal flash must never touch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardLayout {
    board: Board,
    bootloader: Region,
    table: Region,
    app: Region,
    nvs: Region,
    protected: Vec<(String, Region)>,
}

impl BoardLayout {
    /// The layout of a validated board (`Board::load`, `Registry`, `Registry::embedded`).
    ///
    /// # Errors
    ///
    /// The board has no parsed partition table, no app partition or no `nvs` partition. Boards of
    /// the registry never do: `procon-boards` rejects them.
    pub fn from_board(board: &Board) -> Result<BoardLayout, FlashError> {
        let bad = |what: &str| {
            Err(FlashError::Plan(format!(
                "board {:?} has no {what} in its partition table",
                board.id
            )))
        };
        let Some(app) = board.app_partition() else {
            return bad("app partition");
        };
        let Some(nvs) = board.partitions.iter().find(|p| p.is_nvs()) else {
            return bad("nvs partition");
        };
        Ok(BoardLayout {
            bootloader: board.bootloader_region(),
            table: board.partition_table_region(),
            app: app.region(),
            nvs: nvs.region(),
            protected: board.protected_regions(),
            board: board.clone(),
        })
    }

    /// The layout of a board of the registry embedded in the app.
    ///
    /// # Errors
    ///
    /// [`FlashError::UnknownBoard`] when no board has this id.
    pub fn for_board(id: &str) -> Result<BoardLayout, FlashError> {
        let registry = Registry::embedded();
        match registry.get(id) {
            Some(board) => BoardLayout::from_board(board),
            None => Err(FlashError::UnknownBoard {
                id: id.to_owned(),
                known: registry
                    .boards()
                    .iter()
                    .map(|b| b.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            }),
        }
    }

    /// The board this layout belongs to.
    pub fn board(&self) -> &Board {
        &self.board
    }

    /// Board id.
    pub fn id(&self) -> &str {
        &self.board.id
    }

    /// espflash chip name of the board (`esp32`).
    pub fn chip(&self) -> &str {
        &self.board.chip.family
    }

    /// Smallest flash the layout fits in.
    pub fn min_flash(&self) -> u32 {
        self.board.flash.min_size.bytes()
    }

    /// Room of one image: the bootloader up to the table, one sector for the table, the app
    /// partition.
    pub fn region(&self, kind: ImageKind) -> Region {
        match kind {
            ImageKind::Bootloader => self.bootloader,
            ImageKind::PartitionTable => self.table,
            ImageKind::App => self.app,
        }
    }

    /// Flash offset of one image.
    pub fn offset(&self, kind: ImageKind) -> u32 {
        self.region(kind).start
    }

    /// Largest image of this kind.
    pub fn max_len(&self, kind: ImageKind) -> u32 {
        self.region(kind).len()
    }

    /// The `nvs` range: pairing keys and settings. A normal flash never writes it.
    pub fn nvs(&self) -> Region {
        self.nvs
    }

    /// Name of the `nvs` partition.
    pub fn nvs_name(&self) -> &str {
        self.board
            .partitions
            .iter()
            .find(|p| p.is_nvs())
            .map_or("nvs", |p| p.name.as_str())
    }

    /// Every partition a normal flash never writes (`flash.protect`): name and range.
    pub fn protected(&self) -> &[(String, Region)] {
        &self.protected
    }

    /// Name of the app partition.
    pub fn app_name(&self) -> &str {
        &self.board.flash.app_partition
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers the app used before boards were data.
    #[test]
    fn esp32_devkit_layout_equals_the_original_constants() {
        let layout = BoardLayout::for_board("esp32-devkit").unwrap();
        assert_eq!(layout.offset(ImageKind::Bootloader), 0x1000);
        assert_eq!(layout.offset(ImageKind::PartitionTable), 0x8000);
        assert_eq!(layout.offset(ImageKind::App), 0x10000);
        assert_eq!(layout.max_len(ImageKind::Bootloader), 0x7000);
        assert_eq!(layout.max_len(ImageKind::PartitionTable), 0x1000);
        assert_eq!(layout.max_len(ImageKind::App), 0x18_0000);
        assert_eq!(layout.nvs(), Region::new(0x9000, 0x6000));
        assert_eq!(layout.nvs_name(), "nvs");
        assert_eq!(
            layout.protected(),
            [
                ("nvs".to_owned(), Region::new(0x9000, 0x6000)),
                ("phy_init".to_owned(), Region::new(0xF000, 0x1000)),
            ]
        );
        assert_eq!(layout.min_flash(), 4 * 1024 * 1024);
        assert_eq!(layout.chip(), "esp32");
        assert_eq!(layout.app_name(), "factory");
    }

    /// While the C firmware exists its `partitions.csv` is the source of truth for the board
    /// (the `boards` rule 10 keeps both files equal). After the C firmware is deleted this reads
    /// `boards/esp32-devkit/partitions.csv`.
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
        let layout = BoardLayout::for_board("esp32-devkit").unwrap();
        let (nvs, size) = found["nvs"];
        assert_eq!(layout.nvs(), Region::new(nvs, size));
        let (phy, size) = found["phy_init"];
        assert_eq!(layout.protected()[1].1, Region::new(phy, size));
        let (app, size) = found["factory"];
        assert_eq!(layout.region(ImageKind::App), Region::new(app, size));
    }

    #[test]
    fn unknown_board_lists_the_known_ones() {
        let err = BoardLayout::for_board("nope-board").unwrap_err();
        assert_eq!(err.kind(), "unknown-board");
        assert!(err.to_string().contains("esp32-devkit"), "{err}");
    }

    #[test]
    fn image_kinds_have_fixed_file_names() {
        assert_eq!(ImageKind::from_file("firmware.bin"), Some(ImageKind::App));
        assert_eq!(ImageKind::from_file("nvs.bin"), None);
        assert_eq!(round_up_sector(0xC00), 0x1000);
        assert_eq!(round_up_sector(0x1000), 0x1000);
        assert_eq!(round_up_sector(0x1001), 0x2000);
        assert!(Region::new(0x1000, 0x1000).overlaps(Region::new(0x1FFF, 2)));
        assert!(!Region::new(0x1000, 0x1000).overlaps(Region::new(0x2000, 2)));
    }
}
