//! `manifest.json` of a firmware bundle: schema 2 (one entry per board) and, for reading, the
//! schema 1 of the single-board releases up to 0.3.0 (`docs/V2-DESIGN.md` 5.5).
//!
//! The manifest never chooses an offset. Every segment of a board the app knows is checked
//! against that board's layout (`procon-boards`): the offsets must be the layout's, and no
//! segment may reach a protected partition (`nvs`, `phy_init`). A manifest that disagrees is
//! rejected.
//!
//! ```json
//! { "schema": 2, "impl": "c", "version": "0.3.0", "git": "1a2b3c4", "protocol": 2,
//!   "boards": [ { "id": "esp32-devkit", "chip": "esp32", "flash_size": "4MB",
//!     "segments": [ { "file": "esp32-devkit/bootloader.bin", "offset": 4096, "sha256": "..." } ] } ] }
//! ```

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use procon_boards::{FlashSize, Registry};

use crate::error::FlashError;
use crate::layout::{BoardLayout, ImageKind, Region, DEFAULT_BOARD};

/// The schema this crate writes.
pub const SCHEMA: u32 = 2;

/// Which firmware a bundle holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirmwareImpl {
    /// The C firmware (up to 0.3.0; removed in 0.4.0, still named by old bundles and by INFO).
    C,
    /// The Rust firmware (ESP-IDF).
    Rust,
    /// Not said: a schema 1 manifest, or a value a newer tool wrote.
    #[default]
    #[serde(other)]
    Unknown,
}

impl FirmwareImpl {
    /// `c`, `rust` or `unknown`, as in the JSON.
    pub const fn label(self) -> &'static str {
        match self {
            FirmwareImpl::C => "c",
            FirmwareImpl::Rust => "rust",
            FirmwareImpl::Unknown => "unknown",
        }
    }

    /// Parse `c` or `rust` (case-insensitive).
    pub fn parse(text: &str) -> Option<FirmwareImpl> {
        match text.trim().to_ascii_lowercase().as_str() {
            "c" => Some(FirmwareImpl::C),
            "rust" => Some(FirmwareImpl::Rust),
            _ => None,
        }
    }
}

/// One image of a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSegment {
    /// Path relative to the manifest: `<board>/bootloader.bin` (schema 2) or `bootloader.bin`
    /// (schema 1).
    pub file: String,
    /// Flash offset.
    pub offset: u32,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
}

impl ManifestSegment {
    /// Which image this is, from the file name (the folder is ignored).
    pub fn kind(&self) -> Option<ImageKind> {
        ImageKind::from_file(self.file.rsplit('/').next().unwrap_or(&self.file))
    }
}

/// The images of one board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestBoard {
    /// Board id (`esp32-devkit`).
    pub id: String,
    /// espflash chip name.
    pub chip: String,
    /// Flash size the images need (`4MB`).
    pub flash_size: String,
    /// The three images.
    pub segments: Vec<ManifestSegment>,
}

impl ManifestBoard {
    /// The segment of one image kind.
    pub fn segment(&self, kind: ImageKind) -> Option<&ManifestSegment> {
        self.segments.iter().find(|s| s.kind() == Some(kind))
    }

    /// Check the entry against the layout of its board: chip, flash size, protected partitions
    /// and the offsets of the three images.
    pub fn check_layout(&self, layout: &BoardLayout) -> Result<(), FlashError> {
        let bad = |msg: String| Err(FlashError::Manifest(msg));
        if !self.chip.eq_ignore_ascii_case(layout.chip()) {
            return bad(format!(
                "board {:?} says chip {:?}, the board file says {:?}",
                self.id,
                self.chip,
                layout.chip()
            ));
        }
        let min = layout.board().flash.min_size;
        if FlashSize::parse(&self.flash_size) != Some(min) {
            return bad(format!(
                "board {:?} says flash_size {:?}, the board file says {min}",
                self.id, self.flash_size
            ));
        }
        for seg in &self.segments {
            let Some(kind) = seg.kind() else {
                return bad(format!("unknown file {:?}", seg.file));
            };
            // The widest write this image could make, from the offset the manifest claims.
            let reach = Region::new(seg.offset, layout.max_len(kind));
            for (name, protected) in layout.protected() {
                if reach.overlaps(*protected) {
                    return bad(format!(
                        "{} is at offset {:#x} and would write {name} ({:#x}..{:#x}), which a flash never writes",
                        seg.file, seg.offset, protected.start, protected.end
                    ));
                }
            }
            if seg.offset != layout.offset(kind) {
                return bad(format!(
                    "{} is at offset {:#x}, the layout of board {:?} fixes it at {:#x}",
                    seg.file,
                    seg.offset,
                    self.id,
                    layout.offset(kind)
                ));
            }
        }
        Ok(())
    }
}

/// The staged firmware description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Schema the file had (1 or 2). [`Manifest::to_json`] always writes 2.
    pub schema: u32,
    /// C or Rust firmware (unknown for schema 1).
    pub implementation: FirmwareImpl,
    /// Firmware version (`FW_VERSION`, `Cargo.toml`).
    pub version: String,
    /// Short git sha the images were built from.
    pub git: String,
    /// Protocol revision the firmware speaks, when the build said.
    pub protocol: Option<u32>,
    /// One entry per board.
    pub boards: Vec<ManifestBoard>,
}

/// Schema 1 as the 0.2.0 / 0.3.0 `stage-firmware.ps1` wrote it.
#[derive(Deserialize)]
struct WireV1 {
    version: String,
    git: String,
    chip: String,
    flash_size: String,
    segments: Vec<ManifestSegment>,
}

/// Schema 2 on disk.
#[derive(Serialize, Deserialize)]
struct WireV2 {
    schema: u32,
    #[serde(rename = "impl", default)]
    implementation: FirmwareImpl,
    version: String,
    git: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protocol: Option<u32>,
    boards: Vec<ManifestBoard>,
}

impl Manifest {
    /// Parse and validate. A UTF-8 byte order mark is ignored (Windows PowerShell writes one).
    ///
    /// Schema 1 (no `schema` field) becomes one board, [`DEFAULT_BOARD`], with an unknown
    /// implementation. Boards the app does not know are kept (the bundle may be newer than the
    /// app) but cannot be chosen; boards it knows are checked against their layout.
    pub fn parse(bytes: &[u8]) -> Result<Manifest, FlashError> {
        let manifest = Manifest::parse_unchecked(bytes)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parse without the validation of [`Manifest::validate`].
    pub fn parse_unchecked(bytes: &[u8]) -> Result<Manifest, FlashError> {
        let bad = |msg: String| FlashError::Manifest(msg);
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| bad(format!("not valid JSON for a manifest: {e}")))?;
        let schema = match value.get("schema") {
            None => 1,
            Some(v) => v
                .as_u64()
                .ok_or_else(|| bad("schema must be a whole number".into()))?,
        };
        match schema {
            1 => {
                let v: WireV1 = serde_json::from_value(value)
                    .map_err(|e| bad(format!("not a schema 1 manifest: {e}")))?;
                Ok(Manifest {
                    schema: 1,
                    implementation: FirmwareImpl::Unknown,
                    version: v.version,
                    git: v.git,
                    protocol: None,
                    boards: vec![ManifestBoard {
                        id: DEFAULT_BOARD.to_owned(),
                        chip: v.chip,
                        flash_size: v.flash_size,
                        segments: v.segments,
                    }],
                })
            }
            2 => {
                let v: WireV2 = serde_json::from_value(value)
                    .map_err(|e| bad(format!("not a schema 2 manifest: {e}")))?;
                Ok(Manifest {
                    schema: 2,
                    implementation: v.implementation,
                    version: v.version,
                    git: v.git,
                    protocol: v.protocol,
                    boards: v.boards,
                })
            }
            other => Err(bad(format!(
                "schema {other} is not supported: this app reads schema 1 and 2 (is the app older than the firmware?)"
            ))),
        }
    }

    /// The manifest as the file `stage` writes: schema 2, pretty, one final newline.
    pub fn to_json(&self) -> String {
        let wire = WireV2 {
            schema: SCHEMA,
            implementation: self.implementation,
            version: self.version.clone(),
            git: self.git.clone(),
            protocol: self.protocol,
            boards: self.boards.clone(),
        };
        let mut json = serde_json::to_string_pretty(&wire).unwrap_or_default();
        json.push('\n');
        json
    }

    /// Structure of every board, then the layout of every board the app knows.
    pub fn validate(&self) -> Result<(), FlashError> {
        let bad = |msg: String| Err(FlashError::Manifest(msg));
        if self.version.trim().is_empty() {
            return bad("version is empty".into());
        }
        if self.boards.is_empty() {
            return bad("no boards".into());
        }
        for (i, board) in self.boards.iter().enumerate() {
            if !procon_boards::id_is_valid(&board.id) {
                return bad(format!(
                    "board id {:?} is not valid (use 3 to 32 of a-z, 0-9, -)",
                    board.id
                ));
            }
            if self.boards[..i].iter().any(|b| b.id == board.id) {
                return bad(format!("board {:?} appears twice", board.id));
            }
            self.check_structure(board)?;
            if let Some(known) = Registry::embedded().get(&board.id) {
                board.check_layout(&BoardLayout::from_board(known)?)?;
            }
        }
        Ok(())
    }

    fn check_structure(&self, board: &ManifestBoard) -> Result<(), FlashError> {
        let bad = |msg: String| Err(FlashError::Manifest(msg));
        let id = &board.id;
        for kind in ImageKind::ALL {
            let count = board
                .segments
                .iter()
                .filter(|s| s.kind() == Some(kind))
                .count();
            if count != 1 {
                return bad(format!(
                    "board {id:?}: {} must appear exactly once, found {count}",
                    kind.file()
                ));
            }
        }
        for seg in &board.segments {
            let Some(kind) = seg.kind() else {
                return bad(format!("board {id:?}: unknown file {:?}", seg.file));
            };
            // Schema 1 keeps the files next to the manifest; schema 2 puts them in the board's folder.
            let expected = if self.schema == 1 {
                kind.file().to_owned()
            } else {
                format!("{id}/{}", kind.file())
            };
            if seg.file != expected {
                return bad(format!(
                    "board {id:?}: file {:?} must be written {expected:?}",
                    seg.file
                ));
            }
            let hex_ok =
                seg.sha256.len() == 64 && seg.sha256.bytes().all(|b| b.is_ascii_hexdigit());
            if !hex_ok {
                return bad(format!("{} has a malformed sha256", seg.file));
            }
        }
        Ok(())
    }

    /// The entry of one board.
    pub fn board(&self, id: &str) -> Option<&ManifestBoard> {
        self.boards.iter().find(|b| b.id == id)
    }

    /// The board ids, in manifest order.
    pub fn board_ids(&self) -> Vec<&str> {
        self.boards.iter().map(|b| b.id.as_str()).collect()
    }

    /// The entry of a board, or the sentence that says which boards the bundle has.
    pub fn require_board(&self, id: &str) -> Result<&ManifestBoard, FlashError> {
        self.board(id).ok_or_else(|| {
            FlashError::Manifest(format!(
                "this firmware has no image for board {id:?} (it has: {})",
                self.board_ids().join(", ")
            ))
        })
    }

    /// Check one image of one board against its recorded hash.
    pub fn verify_image(
        &self,
        board: &str,
        kind: ImageKind,
        data: &[u8],
    ) -> Result<(), FlashError> {
        let seg = self.require_board(board)?.segment(kind).ok_or_else(|| {
            FlashError::Manifest(format!("{} is not in the manifest", kind.file()))
        })?;
        let actual = sha256_hex(data);
        if !seg.sha256.eq_ignore_ascii_case(&actual) {
            return Err(FlashError::BadImage(format!(
                "{} does not match the manifest (sha256 {actual}, expected {})",
                seg.file,
                seg.sha256.to_ascii_lowercase()
            )));
        }
        Ok(())
    }

    /// What the front-end shows of a bundle. See [`BundleSummary`].
    pub fn summary(&self) -> BundleSummary {
        let registry = Registry::embedded();
        let boards: Vec<BundleBoard> = self
            .boards
            .iter()
            .map(|b| BundleBoard {
                id: b.id.clone(),
                name: registry.get(&b.id).map(|r| r.name.clone()),
                chip: b.chip.clone(),
                flash_size: b.flash_size.clone(),
                segments: b.segments.clone(),
            })
            .collect();
        let main = boards
            .iter()
            .find(|b| b.id == DEFAULT_BOARD)
            .or_else(|| boards.first());
        BundleSummary {
            version: self.version.clone(),
            git: self.git.clone(),
            chip: main.map(|b| b.chip.clone()).unwrap_or_default(),
            flash_size: main.map(|b| b.flash_size.clone()).unwrap_or_default(),
            segments: main.map(|b| b.segments.clone()).unwrap_or_default(),
            implementation: self.implementation,
            protocol: self.protocol,
            boards,
        }
    }
}

/// One board of a [`BundleSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BundleBoard {
    /// Board id.
    pub id: String,
    /// Display name from the board registry, when the app knows the board.
    pub name: Option<String>,
    /// espflash chip name.
    pub chip: String,
    /// Flash size the images need.
    pub flash_size: String,
    /// The three images.
    pub segments: Vec<ManifestSegment>,
}

/// A bundle as the front-end gets it (`firmware_info`). The top-level `version`, `git`, `chip`,
/// `flash_size` and `segments` keep the shape of the single-board `FirmwareManifest` of 0.3.0 (they
/// describe `esp32-devkit`, else the first board), so the panel works unchanged; `impl`,
/// `protocol` and `boards` carry the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BundleSummary {
    /// Firmware version.
    pub version: String,
    /// Short git sha.
    pub git: String,
    /// Chip of the main board.
    pub chip: String,
    /// Flash size of the main board.
    pub flash_size: String,
    /// Images of the main board.
    pub segments: Vec<ManifestSegment>,
    /// `c`, `rust` or `unknown`.
    #[serde(rename = "impl")]
    pub implementation: FirmwareImpl,
    /// Protocol revision, when known.
    pub protocol: Option<u32>,
    /// Every board of the bundle.
    pub boards: Vec<BundleBoard>,
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A schema 2 manifest for `esp32-devkit` over the given images.
    pub(crate) fn sample(bootloader: &[u8], partitions: &[u8], app: &[u8]) -> Manifest {
        let layout = BoardLayout::for_board("esp32-devkit").unwrap();
        let seg = |kind: ImageKind, data: &[u8]| ManifestSegment {
            file: format!("esp32-devkit/{}", kind.file()),
            offset: layout.offset(kind),
            sha256: sha256_hex(data),
        };
        Manifest {
            schema: 2,
            implementation: FirmwareImpl::C,
            version: "0.3.0".into(),
            git: "abc1234".into(),
            protocol: Some(2),
            boards: vec![ManifestBoard {
                id: "esp32-devkit".into(),
                chip: "esp32".into(),
                flash_size: "4MB".into(),
                segments: vec![
                    seg(ImageKind::Bootloader, bootloader),
                    seg(ImageKind::PartitionTable, partitions),
                    seg(ImageKind::App, app),
                ],
            }],
        }
    }

    const V1: &str = r#"{ "version": "0.2.0", "git": "abc1234", "chip": "esp32", "flash_size": "4MB",
          "segments": [
            {"file": "bootloader.bin", "offset": 4096,
             "sha256": "9f2c0e7a51d4b8a63c1f0d92e47b5a8860c3de14f7a29b0e5d68c13a47f2b9d0"},
            {"file": "partitions.bin", "offset": 32768,
             "sha256": "5b1e44c0a97d3f28e6b0a41c9d57e2f38a60c4b1d9e7f5a32c80b6d14e9a7c53"},
            {"file": "firmware.bin", "offset": 65536,
             "sha256": "c3a87d51e0f2946b8d1c5a73e9f04b26a8d3c7e1f5902b64a0d8e3c7b15f9a42"} ] }"#;

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn v2_round_trips_through_json_with_and_without_bom() {
        let m = sample(b"a", b"b", b"c");
        let json = m.to_json();
        assert!(json.ends_with("}\n"));
        assert!(json.contains("\"schema\": 2") && json.contains("\"impl\": \"c\""));
        assert_eq!(Manifest::parse(json.as_bytes()).unwrap(), m);
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(json.as_bytes());
        assert_eq!(Manifest::parse(&bom).unwrap(), m);
    }

    #[test]
    fn parses_the_design_example_shape() {
        let json = r#"{ "schema": 2, "impl": "rust", "version": "0.4.0", "git": "1a2b3c4", "protocol": 2,
          "boards": [ { "id": "esp32-devkit", "chip": "esp32", "flash_size": "4MB", "segments": [
            {"file": "esp32-devkit/bootloader.bin", "offset": 4096,
             "sha256": "9f2c0e7a51d4b8a63c1f0d92e47b5a8860c3de14f7a29b0e5d68c13a47f2b9d0"},
            {"file": "esp32-devkit/partitions.bin", "offset": 32768,
             "sha256": "5b1e44c0a97d3f28e6b0a41c9d57e2f38a60c4b1d9e7f5a32c80b6d14e9a7c53"},
            {"file": "esp32-devkit/firmware.bin", "offset": 65536,
             "sha256": "c3a87d51e0f2946b8d1c5a73e9f04b26a8d3c7e1f5902b64a0d8e3c7b15f9a42"} ] } ] }"#;
        let m = Manifest::parse(json.as_bytes()).unwrap();
        assert_eq!(m.schema, 2);
        assert_eq!(m.implementation, FirmwareImpl::Rust);
        assert_eq!(m.protocol, Some(2));
        let board = m.board("esp32-devkit").unwrap();
        assert_eq!(board.segment(ImageKind::App).unwrap().offset, 0x10000);
    }

    #[test]
    fn schema_1_reads_as_one_esp32_devkit_with_unknown_impl() {
        let m = Manifest::parse(V1.as_bytes()).unwrap();
        assert_eq!(m.schema, 1);
        assert_eq!(m.implementation, FirmwareImpl::Unknown);
        assert_eq!(m.board_ids(), ["esp32-devkit"]);
        assert_eq!(m.version, "0.2.0");
        let seg = m
            .board("esp32-devkit")
            .unwrap()
            .segment(ImageKind::Bootloader)
            .unwrap();
        assert_eq!((seg.file.as_str(), seg.offset), ("bootloader.bin", 0x1000));
        // an explicit "schema": 1 is the same file
        let explicit = V1.replacen('{', "{ \"schema\": 1,", 1);
        assert_eq!(Manifest::parse(explicit.as_bytes()).unwrap(), m);
        // and writing it back gives schema 2 with the board folder
        let json = m.to_json();
        assert!(json.contains("\"schema\": 2"));
        assert_eq!(json.matches("\"file\": \"bootloader.bin\"").count(), 1);
    }

    #[test]
    fn a_newer_schema_is_refused_with_a_sentence() {
        let err = Manifest::parse(br#"{"schema": 3, "boards": []}"#).unwrap_err();
        assert_eq!(err.kind(), "manifest");
        assert!(
            err.to_string().contains("schema 3 is not supported"),
            "{err}"
        );
        assert!(Manifest::parse(br#"{"schema": "two"}"#).is_err());
    }

    #[test]
    fn v1_and_v2_with_the_wrong_chip_size_or_offset_are_rejected() {
        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].chip = "esp32s3".into();
        assert_eq!(m.validate().unwrap_err().kind(), "manifest");

        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].flash_size = "2MB".into();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[1].offset = 0x7000;
        let err = m.validate().unwrap_err();
        assert!(err.to_string().contains("fixes it at 0x8000"), "{err}");

        let v1_wrong_offset = V1.replace("65536", "69632");
        assert!(Manifest::parse(v1_wrong_offset.as_bytes()).is_err());
    }

    #[test]
    fn a_v2_segment_over_nvs_is_rejected_by_name() {
        // the app image moved onto nvs
        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[2].offset = 0x9000;
        let err = m.validate().unwrap_err();
        assert_eq!(err.kind(), "manifest");
        assert!(err.to_string().contains("would write nvs"), "{err}");

        // the partition table that starts inside phy_init
        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[1].offset = 0xF000;
        assert!(m.validate().unwrap_err().to_string().contains("phy_init"));

        // a bootloader whose room would run into the table is not an nvs problem, but still wrong
        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[0].offset = 0x2000;
        assert!(m.validate().is_err());
    }

    #[test]
    fn rejects_missing_duplicate_or_unknown_segments() {
        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments.pop();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[1] = m.boards[0].segments[0].clone();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[0].file = "esp32-devkit/nvs.bin".into();
        assert!(m.validate().is_err());
    }

    #[test]
    fn rejects_paths_that_leave_the_board_folder() {
        for file in [
            "../firmware.bin",
            "esp32-devkit/../firmware.bin",
            "other-board/firmware.bin",
            "firmware.bin",
            "esp32-devkit\\firmware.bin",
            "/etc/firmware.bin",
        ] {
            let mut m = sample(b"a", b"b", b"c");
            m.boards[0].segments[2].file = file.into();
            assert!(m.validate().is_err(), "{file} must be refused");
        }
    }

    #[test]
    fn rejects_bad_ids_duplicates_empty_and_a_malformed_hash() {
        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].segments[0].sha256 = "xyz".into();
        assert!(m.validate().is_err());
        assert!(Manifest::parse(b"not json").is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.boards.push(m.boards[0].clone());
        assert!(m.validate().unwrap_err().to_string().contains("twice"));

        let mut m = sample(b"a", b"b", b"c");
        m.boards[0].id = "ESP32 Devkit".into();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.boards.clear();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.version = " ".into();
        assert!(m.validate().is_err());
    }

    #[test]
    fn a_board_the_app_does_not_know_is_kept_but_cannot_be_chosen() {
        let mut m = sample(b"a", b"b", b"c");
        let mut other = m.boards[0].clone();
        other.id = "future-board".into();
        for s in &mut other.segments {
            s.file = s.file.replace("esp32-devkit", "future-board");
        }
        other.chip = "esp32p9".into();
        m.boards.push(other);
        m.validate().unwrap();
        assert_eq!(m.board_ids(), ["esp32-devkit", "future-board"]);
        assert!(m.require_board("esp32-devkit").is_ok());
        let err = m.require_board("other").unwrap_err();
        assert!(
            err.to_string().contains("esp32-devkit, future-board"),
            "{err}"
        );
    }

    #[test]
    fn verify_image_catches_a_changed_file() {
        let m = sample(b"boot", b"parts", b"app");
        m.verify_image("esp32-devkit", ImageKind::App, b"app")
            .unwrap();
        let err = m
            .verify_image("esp32-devkit", ImageKind::App, b"app!")
            .unwrap_err();
        assert_eq!(err.kind(), "bad-image");
        assert!(m
            .verify_image("nope-board", ImageKind::App, b"app")
            .is_err());
    }

    #[test]
    fn summary_keeps_the_single_board_shape_for_the_panel() {
        let m = sample(b"a", b"b", b"c");
        let json = serde_json::to_value(m.summary()).unwrap();
        assert_eq!(json["version"], "0.3.0");
        assert_eq!(json["git"], "abc1234");
        assert_eq!(json["chip"], "esp32");
        assert_eq!(json["flash_size"], "4MB");
        assert_eq!(json["segments"].as_array().unwrap().len(), 3);
        assert_eq!(json["impl"], "c");
        assert_eq!(json["protocol"], 2);
        assert_eq!(json["boards"][0]["id"], "esp32-devkit");
        assert_eq!(json["boards"][0]["name"], "ESP32 DevKit (ESP32-WROOM-32)");
    }

    #[test]
    fn impl_labels_parse_and_unknown_values_do_not_break_reading() {
        assert_eq!(FirmwareImpl::parse(" Rust "), Some(FirmwareImpl::Rust));
        assert_eq!(FirmwareImpl::parse("zig"), None);
        assert_eq!(FirmwareImpl::C.label(), "c");
        let json = sample(b"a", b"b", b"c")
            .to_json()
            .replace("\"impl\": \"c\"", "\"impl\": \"zig\"");
        assert_eq!(
            Manifest::parse(json.as_bytes()).unwrap().implementation,
            FirmwareImpl::Unknown
        );
    }
}
