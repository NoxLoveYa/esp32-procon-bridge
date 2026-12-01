//! `manifest.json`: describes the three staged images (written by `scripts/stage-firmware.ps1`).
//!
//! The manifest never chooses an offset: they are fixed by the layout, and a manifest that
//! disagrees is rejected.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::FlashError;
use crate::layout::{ImageKind, MANIFEST_CHIP, MANIFEST_FLASH_SIZE};

/// One image of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSegment {
    /// File name (`bootloader.bin`, `partitions.bin`, `firmware.bin`).
    pub file: String,
    /// Flash offset.
    pub offset: u32,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: String,
}

/// The staged firmware description; serialises to the `FirmwareManifest` of the front-end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// `FW_VERSION` of `firmware/src/main.c`.
    pub version: String,
    /// Short git sha the images were built from.
    pub git: String,
    /// Always `esp32`.
    pub chip: String,
    /// Always `4MB`.
    pub flash_size: String,
    /// The three images.
    pub segments: Vec<ManifestSegment>,
}

impl Manifest {
    /// Parse and validate. A UTF-8 byte order mark is ignored (Windows PowerShell writes one).
    pub fn parse(bytes: &[u8]) -> Result<Manifest, FlashError> {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        let manifest: Manifest = serde_json::from_slice(bytes)
            .map_err(|e| FlashError::Manifest(format!("not valid JSON for a manifest: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Chip, flash size, exactly the three known files at their fixed offsets, well-formed hashes.
    pub fn validate(&self) -> Result<(), FlashError> {
        let bad = |msg: String| Err(FlashError::Manifest(msg));
        if !self.chip.eq_ignore_ascii_case(MANIFEST_CHIP) {
            return bad(format!(
                "chip is {:?}, only {MANIFEST_CHIP:?} is supported",
                self.chip
            ));
        }
        if !self.flash_size.eq_ignore_ascii_case(MANIFEST_FLASH_SIZE) {
            return bad(format!(
                "flash_size is {:?}, expected {MANIFEST_FLASH_SIZE:?}",
                self.flash_size
            ));
        }
        if self.version.trim().is_empty() {
            return bad("version is empty".into());
        }
        for kind in ImageKind::ALL {
            let count = self
                .segments
                .iter()
                .filter(|s| s.file == kind.file())
                .count();
            if count != 1 {
                return bad(format!(
                    "{} must appear exactly once, found {count}",
                    kind.file()
                ));
            }
        }
        for seg in &self.segments {
            let Some(kind) = ImageKind::from_file(&seg.file) else {
                return bad(format!("unknown file {:?}", seg.file));
            };
            if seg.offset != kind.offset() {
                return bad(format!(
                    "{} is at offset {:#x}, the layout fixes it at {:#x}",
                    seg.file,
                    seg.offset,
                    kind.offset()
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

    /// The segment of one image kind (present after `validate`).
    pub fn segment(&self, kind: ImageKind) -> Option<&ManifestSegment> {
        self.segments.iter().find(|s| s.file == kind.file())
    }

    /// Check one image against its recorded hash.
    pub fn verify_image(&self, kind: ImageKind, data: &[u8]) -> Result<(), FlashError> {
        let seg = self.segment(kind).ok_or_else(|| {
            FlashError::Manifest(format!("{} is not in the manifest", kind.file()))
        })?;
        let actual = sha256_hex(data);
        if !seg.sha256.eq_ignore_ascii_case(&actual) {
            return Err(FlashError::BadImage(format!(
                "{} does not match the manifest (sha256 {actual}, expected {})",
                kind.file(),
                seg.sha256.to_ascii_lowercase()
            )));
        }
        Ok(())
    }
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample(bootloader: &[u8], partitions: &[u8], app: &[u8]) -> Manifest {
        let seg = |kind: ImageKind, data: &[u8]| ManifestSegment {
            file: kind.file().into(),
            offset: kind.offset(),
            sha256: sha256_hex(data),
        };
        Manifest {
            version: "0.2.0".into(),
            git: "abc1234".into(),
            chip: "esp32".into(),
            flash_size: "4MB".into(),
            segments: vec![
                seg(ImageKind::Bootloader, bootloader),
                seg(ImageKind::PartitionTable, partitions),
                seg(ImageKind::App, app),
            ],
        }
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn round_trips_through_json_with_and_without_bom() {
        let m = sample(b"a", b"b", b"c");
        let json = serde_json::to_vec_pretty(&m).unwrap();
        assert_eq!(Manifest::parse(&json).unwrap(), m);
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(&json);
        assert_eq!(Manifest::parse(&bom).unwrap(), m);
    }

    #[test]
    fn parses_the_design_example_shape() {
        let json =
            br#"{ "version": "0.2.0", "git": "abc1234", "chip": "esp32", "flash_size": "4MB",
          "segments": [
            {"file": "bootloader.bin", "offset": 4096,
             "sha256": "9f2c0e7a51d4b8a63c1f0d92e47b5a8860c3de14f7a29b0e5d68c13a47f2b9d0"},
            {"file": "partitions.bin", "offset": 32768,
             "sha256": "5b1e44c0a97d3f28e6b0a41c9d57e2f38a60c4b1d9e7f5a32c80b6d14e9a7c53"},
            {"file": "firmware.bin", "offset": 65536,
             "sha256": "c3a87d51e0f2946b8d1c5a73e9f04b26a8d3c7e1f5902b64a0d8e3c7b15f9a42"} ] }"#;
        let m = Manifest::parse(json).unwrap();
        assert_eq!(m.segment(ImageKind::App).unwrap().offset, 0x10000);
    }

    #[test]
    fn rejects_a_wrong_chip_size_or_offset() {
        let mut m = sample(b"a", b"b", b"c");
        m.chip = "esp32s3".into();
        assert_eq!(m.validate().unwrap_err().kind(), "manifest");

        let mut m = sample(b"a", b"b", b"c");
        m.flash_size = "2MB".into();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.segments[2].offset = 0x9000; // would land on NVS
        assert!(m.validate().is_err());
    }

    #[test]
    fn rejects_missing_duplicate_or_unknown_segments() {
        let mut m = sample(b"a", b"b", b"c");
        m.segments.pop();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.segments[1] = m.segments[0].clone();
        assert!(m.validate().is_err());

        let mut m = sample(b"a", b"b", b"c");
        m.segments[0].file = "nvs.bin".into();
        assert!(m.validate().is_err());
    }

    #[test]
    fn rejects_a_malformed_hash_and_bad_json() {
        let mut m = sample(b"a", b"b", b"c");
        m.segments[0].sha256 = "xyz".into();
        assert!(m.validate().is_err());
        assert!(Manifest::parse(b"not json").is_err());
    }

    #[test]
    fn verify_image_catches_a_changed_file() {
        let m = sample(b"boot", b"parts", b"app");
        m.verify_image(ImageKind::App, b"app").unwrap();
        let err = m.verify_image(ImageKind::App, b"app!").unwrap_err();
        assert_eq!(err.kind(), "bad-image");
    }
}
