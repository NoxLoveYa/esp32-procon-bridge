//! Firmware images of one board in memory, from the places the app gets them:
//!
//! - bundled: bytes embedded in the exe plus their `manifest.json` (one entry per board);
//! - a folder: a staged bundle (`manifest.json` and one folder per board), a build folder
//!   (`firmware/.pio/build/esp32dev`, a CI artifact) with the three `.bin` files, with or without
//!   a manifest;
//! - one merged image written at 0x0 (`esptool merge_bin`).
//!
//! Every image set is for one board and is checked against that board's layout (`procon-boards`).
//! Every constructor runs the image checks, so a bad file fails when it is picked, before the
//! bridge is stopped for a flash.

use std::fs;
use std::path::Path;

use crate::error::FlashError;
use crate::layout::{BoardLayout, ImageKind, IMAGE_MAGIC, PARTITION_ENTRY_MAGIC};
use crate::manifest::{FirmwareImpl, Manifest};
use crate::partition_table;

/// Where the images came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSource {
    /// Embedded in the app.
    Bundled,
    /// A folder.
    Folder,
    /// One merged image file.
    MergedFile,
}

impl ImageSource {
    /// Short text for logs and the plan printout.
    pub fn label(self) -> &'static str {
        match self {
            ImageSource::Bundled => "bundled",
            ImageSource::Folder => "folder",
            ImageSource::MergedFile => "merged image",
        }
    }
}

/// The three images of one firmware build for one board, checked.
#[derive(Debug, Clone)]
pub struct FirmwareImages {
    source: ImageSource,
    layout: BoardLayout,
    implementation: FirmwareImpl,
    version: Option<String>,
    git: Option<String>,
    bootloader: Vec<u8>,
    partitions: Vec<u8>,
    app: Vec<u8>,
}

/// The pieces a constructor hands to [`FirmwareImages::new`].
struct Meta {
    source: ImageSource,
    implementation: FirmwareImpl,
    version: Option<String>,
    git: Option<String>,
}

impl FirmwareImages {
    /// Bundled images of one board. `manifest_json` is the bundle's `manifest.json`; `file` gives
    /// the bytes of a path of the manifest (`esp32-devkit/firmware.bin`). The manifest must match
    /// the bytes (sha256) and the board's layout.
    pub fn from_bundled<'a>(
        manifest_json: &[u8],
        board: &str,
        file: &dyn Fn(&str) -> Option<&'a [u8]>,
    ) -> Result<Self, FlashError> {
        let layout = BoardLayout::for_board(board)?;
        let manifest = Manifest::parse(manifest_json)?;
        let entry = manifest.require_board(board)?;
        entry.check_layout(&layout)?;
        let mut data: Vec<&[u8]> = Vec::new();
        for kind in ImageKind::ALL {
            let seg = entry.segment(kind).ok_or_else(|| {
                FlashError::Manifest(format!("{} is not in the manifest", kind.file()))
            })?;
            let bytes = file(&seg.file).ok_or_else(|| {
                FlashError::Manifest(format!("the bundle does not contain {}", seg.file))
            })?;
            manifest.verify_image(board, kind, bytes)?;
            data.push(bytes);
        }
        Self::new(
            layout,
            Meta {
                source: ImageSource::Bundled,
                implementation: manifest.implementation,
                version: Some(manifest.version),
                git: Some(manifest.git),
            },
            data[0].to_vec(),
            data[1].to_vec(),
            data[2].to_vec(),
        )
    }

    /// A folder for one board. Three shapes work:
    ///
    /// - a staged bundle: `manifest.json` (schema 1 or 2) and the files it lists. The files are
    ///   verified against it and the version comes from it;
    /// - a build folder: `bootloader.bin`, `partitions.bin`, `firmware.bin`, no manifest;
    /// - a folder holding a `<board>/` folder of the build shape, no manifest.
    pub fn from_dir(dir: &Path, board: &str) -> Result<Self, FlashError> {
        let layout = BoardLayout::for_board(board)?;
        let read = |path: std::path::PathBuf| {
            fs::read(&path).map_err(|source| FlashError::ReadFile { path, source })
        };

        let manifest_path = dir.join("manifest.json");
        if manifest_path.is_file() {
            let manifest = Manifest::parse(&read(manifest_path)?)?;
            let entry = manifest.require_board(board)?;
            entry.check_layout(&layout)?;
            let mut data = Vec::new();
            for kind in ImageKind::ALL {
                let seg = entry.segment(kind).ok_or_else(|| {
                    FlashError::Manifest(format!("{} is not in the manifest", kind.file()))
                })?;
                let bytes = read(dir.join(&seg.file))?;
                manifest.verify_image(board, kind, &bytes)?;
                data.push(bytes);
            }
            let app = data.pop().unwrap_or_default();
            let partitions = data.pop().unwrap_or_default();
            let bootloader = data.pop().unwrap_or_default();
            return Self::new(
                layout,
                Meta {
                    source: ImageSource::Folder,
                    implementation: manifest.implementation,
                    version: Some(manifest.version),
                    git: Some(manifest.git),
                },
                bootloader,
                partitions,
                app,
            );
        }

        let flat = if !dir.join(ImageKind::Bootloader.file()).is_file() && dir.join(board).is_dir()
        {
            dir.join(board)
        } else {
            dir.to_path_buf()
        };
        let bootloader = read(flat.join(ImageKind::Bootloader.file()))?;
        let partitions = read(flat.join(ImageKind::PartitionTable.file()))?;
        let app = read(flat.join(ImageKind::App.file()))?;
        Self::new(
            layout,
            Meta {
                source: ImageSource::Folder,
                implementation: FirmwareImpl::Unknown,
                version: None,
                git: None,
            },
            bootloader,
            partitions,
            app,
        )
    }

    /// One merged image that starts at flash address 0, for one board.
    ///
    /// Only the bootloader, the partition table and the app are taken from it. Whatever it holds
    /// over the protected partitions (`nvs`, `phy_init`) is ignored, so a merged image keeps the
    /// pairing like the split images do.
    pub fn from_merged(image: &[u8], board: &str) -> Result<Self, FlashError> {
        let layout = BoardLayout::for_board(board)?;
        let bad = |msg: String| Err(FlashError::BadImage(format!("merged image: {msg}")));
        let bootloader = layout.region(ImageKind::Bootloader);
        let table = layout.region(ImageKind::PartitionTable);
        let app = layout.region(ImageKind::App);
        let (boot_start, boot_end) = (bootloader.start as usize, bootloader.end as usize);
        let (table_start, table_end) = (table.start as usize, table.end as usize);
        let (app_start, app_end) = (app.start as usize, app.end as usize);
        if image.len() <= app_start {
            return bad(format!(
                "too short, it must contain the app at {:#x}",
                app.start
            ));
        }
        if image.len() > app_end {
            return bad(format!(
                "larger than the {} partition ends ({app_end:#x})",
                layout.app_name()
            ));
        }
        if image[..boot_start].iter().any(|&b| b != 0xFF) {
            return bad(format!(
                "data below {:#x} (the image must start at flash address 0)",
                bootloader.start
            ));
        }
        Self::new(
            layout,
            Meta {
                source: ImageSource::MergedFile,
                implementation: FirmwareImpl::Unknown,
                version: None,
                git: None,
            },
            image[boot_start..boot_end].to_vec(),
            image[table_start..table_end].to_vec(),
            image[app_start..].to_vec(),
        )
    }

    /// A folder (see [`FirmwareImages::from_dir`]) or one merged image file, for one board.
    pub fn from_path(path: &Path, board: &str) -> Result<Self, FlashError> {
        if path.is_dir() {
            return Self::from_dir(path, board);
        }
        let bytes = fs::read(path).map_err(|source| FlashError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_merged(&bytes, board)
    }

    fn new(
        layout: BoardLayout,
        meta: Meta,
        bootloader: Vec<u8>,
        partitions: Vec<u8>,
        app: Vec<u8>,
    ) -> Result<Self, FlashError> {
        check_images(&layout, &bootloader, &partitions, &app)?;
        Ok(FirmwareImages {
            source: meta.source,
            layout,
            implementation: meta.implementation,
            version: meta.version,
            git: meta.git,
            bootloader,
            partitions,
            app,
        })
    }

    /// Where the images came from.
    pub fn source(&self) -> ImageSource {
        self.source
    }

    /// Id of the board these images are for.
    pub fn board_id(&self) -> &str {
        self.layout.id()
    }

    /// Flash layout of that board.
    pub fn layout(&self) -> &BoardLayout {
        &self.layout
    }

    /// C or Rust firmware, known when a schema 2 manifest came with the images.
    pub fn implementation(&self) -> FirmwareImpl {
        self.implementation
    }

    /// Firmware version, known when a manifest came with the images.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Short git sha, known when a manifest came with the images.
    pub fn git(&self) -> Option<&str> {
        self.git.as_deref()
    }

    /// Bytes of one image.
    pub fn data(&self, kind: ImageKind) -> &[u8] {
        match kind {
            ImageKind::Bootloader => &self.bootloader,
            ImageKind::PartitionTable => &self.partitions,
            ImageKind::App => &self.app,
        }
    }
}

/// Offset of the chip id (u16, little endian) in the ESP image header (`esp_image_header_t.chip_id`).
const IMAGE_HEADER_CHIP_ID: usize = 12;

/// `esp_chip_id_t` of an espflash chip name; `None` for a family this table does not know (then the
/// header is not compared: a wrong claim would refuse a good image).
fn chip_id(family: &str) -> Option<u16> {
    Some(match family.to_ascii_lowercase().as_str() {
        "esp32" => 0x0000,
        "esp32s2" => 0x0002,
        "esp32c3" => 0x0005,
        "esp32s3" => 0x0009,
        "esp32c2" => 0x000C,
        "esp32c6" => 0x000D,
        "esp32h2" => 0x0010,
        "esp32p4" => 0x0012,
        "esp32c5" => 0x0017,
        _ => return None,
    })
}

/// The espflash name of an `esp_chip_id_t`, for the refusal sentence.
fn chip_name(id: u16) -> Option<&'static str> {
    [
        "esp32", "esp32s2", "esp32c3", "esp32s3", "esp32c2", "esp32c6", "esp32h2", "esp32p4",
        "esp32c5",
    ]
    .into_iter()
    .find(|name| chip_id(name) == Some(id))
}

/// Checks that hold for every source: magic bytes, region sizes of the board, and a partition
/// table that keeps the protected partitions and the app where the board file says.
pub(crate) fn check_images(
    layout: &BoardLayout,
    bootloader: &[u8],
    partitions: &[u8],
    app: &[u8],
) -> Result<(), FlashError> {
    let bad = |msg: String| Err(FlashError::BadImage(msg));
    let boot_max = layout.max_len(ImageKind::Bootloader);
    let table_max = layout.max_len(ImageKind::PartitionTable);
    let app_max = layout.max_len(ImageKind::App);
    if bootloader.first() != Some(&IMAGE_MAGIC) {
        return bad("bootloader.bin does not start with 0xE9".into());
    }
    if bootloader.len() > boot_max as usize {
        return bad(format!(
            "bootloader.bin is {} bytes, the room before the partition table is {boot_max}",
            bootloader.len()
        ));
    }
    if partitions.len() < 2 || partitions[..2] != PARTITION_ENTRY_MAGIC {
        return bad("partitions.bin is not a partition table".into());
    }
    if partitions.len() > table_max as usize {
        return bad(format!(
            "partitions.bin is {} bytes, the table holds {table_max}",
            partitions.len()
        ));
    }
    if app.first() != Some(&IMAGE_MAGIC) {
        return bad("firmware.bin does not start with 0xE9".into());
    }
    // The image header's chip id (bytes 12 and 13, little endian): an image built for another chip family
    // would boot-loop, or not boot at all, so it is refused here with the board's chip named.
    let Some(&[lo, hi]) = app.get(IMAGE_HEADER_CHIP_ID..IMAGE_HEADER_CHIP_ID + 2) else {
        return bad("firmware.bin is too short to hold an image header".into());
    };
    let image_chip = u16::from_le_bytes([lo, hi]);
    if let Some(board_chip) = chip_id(layout.chip()) {
        if image_chip != board_chip {
            return bad(format!(
                "firmware.bin is built for chip id {image_chip:#06x}{}, board {} has {} (chip id {board_chip:#06x})",
                chip_name(image_chip).map_or_else(String::new, |n| format!(" ({n})")),
                layout.id(),
                layout.chip()
            ));
        }
    }
    if app.len() > app_max as usize {
        return bad(format!(
            "firmware.bin is {} bytes, the {} partition holds {app_max} ({app_max:#x})",
            app.len(),
            layout.app_name()
        ));
    }
    partition_table::check_layout(partitions, app.len(), layout)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::layout::DEFAULT_BOARD;
    use crate::manifest::tests::sample;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    pub(crate) fn good_bootloader() -> Vec<u8> {
        let mut b = vec![IMAGE_MAGIC; 1];
        b.extend((0..18_319u32).map(|i| (i % 251) as u8));
        b
    }

    pub(crate) fn good_partitions() -> Vec<u8> {
        partition_table::build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (1, 1, 0xF000, 0x1000, "phy_init"),
            (0, 0, 0x10000, 0x18_0000, "factory"),
        ])
    }

    pub(crate) fn good_app(len: usize) -> Vec<u8> {
        let mut a = vec![0x5Au8; len];
        a[0] = IMAGE_MAGIC;
        set_chip_id(&mut a, 0x0000); // ESP32
        a
    }

    /// Set the chip id of the image header (bytes 12 and 13).
    pub(crate) fn set_chip_id(app: &mut [u8], id: u16) {
        app[12..14].copy_from_slice(&id.to_le_bytes());
    }

    pub(crate) fn good_images() -> FirmwareImages {
        FirmwareImages::new(
            BoardLayout::for_board(DEFAULT_BOARD).unwrap(),
            Meta {
                source: ImageSource::Folder,
                implementation: FirmwareImpl::C,
                version: Some("0.2.0".into()),
                git: None,
            },
            good_bootloader(),
            good_partitions(),
            good_app(0x2_0000),
        )
        .unwrap()
    }

    /// A self-deleting scratch folder.
    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new() -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "firmware-flash-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn layout() -> BoardLayout {
        BoardLayout::for_board(DEFAULT_BOARD).unwrap()
    }

    fn write_split(dir: &Path, boot: &[u8], parts: &[u8], app: &[u8]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("bootloader.bin"), boot).unwrap();
        fs::write(dir.join("partitions.bin"), parts).unwrap();
        fs::write(dir.join("firmware.bin"), app).unwrap();
    }

    #[test]
    fn folder_without_manifest_has_no_version() {
        let tmp = TempDir::new();
        write_split(
            &tmp.0,
            &good_bootloader(),
            &good_partitions(),
            &good_app(4096),
        );
        let images = FirmwareImages::from_dir(&tmp.0, DEFAULT_BOARD).unwrap();
        assert_eq!(images.version(), None);
        assert_eq!(images.source(), ImageSource::Folder);
        assert_eq!(images.board_id(), "esp32-devkit");
        assert_eq!(images.implementation(), FirmwareImpl::Unknown);
        assert_eq!(images.data(ImageKind::App).len(), 4096);
        // from_path reaches the same code for a folder
        assert!(FirmwareImages::from_path(&tmp.0, DEFAULT_BOARD).is_ok());
    }

    #[test]
    fn a_folder_of_board_folders_without_manifest_uses_the_boards_folder() {
        let tmp = TempDir::new();
        write_split(
            &tmp.0.join("esp32-devkit"),
            &good_bootloader(),
            &good_partitions(),
            &good_app(4096),
        );
        let images = FirmwareImages::from_dir(&tmp.0, DEFAULT_BOARD).unwrap();
        assert_eq!(images.data(ImageKind::App).len(), 4096);
    }

    #[test]
    fn schema_2_bundle_folder_is_verified_and_names_the_implementation() {
        let tmp = TempDir::new();
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        write_split(&tmp.0.join("esp32-devkit"), &b, &p, &a);
        fs::write(tmp.0.join("manifest.json"), sample(&b, &p, &a).to_json()).unwrap();
        let images = FirmwareImages::from_dir(&tmp.0, DEFAULT_BOARD).unwrap();
        assert_eq!(images.version(), Some("0.3.0"));
        assert_eq!(images.git(), Some("abc1234"));
        assert_eq!(images.implementation(), FirmwareImpl::C);

        // A file changed after staging no longer matches.
        let mut changed = a.clone();
        changed[100] ^= 1;
        fs::write(tmp.0.join("esp32-devkit").join("firmware.bin"), changed).unwrap();
        let err = FirmwareImages::from_dir(&tmp.0, DEFAULT_BOARD).unwrap_err();
        assert_eq!(err.kind(), "bad-image");
    }

    #[test]
    fn schema_1_folder_still_flashes() {
        let tmp = TempDir::new();
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        write_split(&tmp.0, &b, &p, &a);
        let manifest = format!(
            r#"{{ "version": "0.2.0", "git": "abc1234", "chip": "esp32", "flash_size": "4MB",
              "segments": [
                {{"file": "bootloader.bin", "offset": 4096, "sha256": "{}"}},
                {{"file": "partitions.bin", "offset": 32768, "sha256": "{}"}},
                {{"file": "firmware.bin", "offset": 65536, "sha256": "{}"}} ] }}"#,
            crate::manifest::sha256_hex(&b),
            crate::manifest::sha256_hex(&p),
            crate::manifest::sha256_hex(&a)
        );
        fs::write(tmp.0.join("manifest.json"), manifest).unwrap();
        let images = FirmwareImages::from_dir(&tmp.0, DEFAULT_BOARD).unwrap();
        assert_eq!(images.version(), Some("0.2.0"));
        assert_eq!(images.implementation(), FirmwareImpl::Unknown);
    }

    #[test]
    fn a_manifest_without_the_chosen_board_names_the_boards_it_has() {
        let tmp = TempDir::new();
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        write_split(&tmp.0.join("esp32-devkit"), &b, &p, &a);
        fs::write(tmp.0.join("manifest.json"), sample(&b, &p, &a).to_json()).unwrap();
        let err = FirmwareImages::from_dir(&tmp.0, "esp32-other").unwrap_err();
        assert_eq!(err.kind(), "unknown-board");
    }

    #[test]
    fn missing_file_names_the_file() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("bootloader.bin"), good_bootloader()).unwrap();
        let err = FirmwareImages::from_dir(&tmp.0, DEFAULT_BOARD).unwrap_err();
        assert_eq!(err.kind(), "read-file");
        assert!(err.to_string().contains("partitions.bin"));
    }

    #[test]
    fn bundled_checks_hashes_and_picks_the_board() {
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        let json = sample(&b, &p, &a).to_json();
        let files = |name: &str| -> Option<&[u8]> {
            match name {
                "esp32-devkit/bootloader.bin" => Some(&b),
                "esp32-devkit/partitions.bin" => Some(&p),
                "esp32-devkit/firmware.bin" => Some(&a),
                _ => None,
            }
        };
        let images = FirmwareImages::from_bundled(json.as_bytes(), DEFAULT_BOARD, &files).unwrap();
        assert_eq!(images.source(), ImageSource::Bundled);
        assert_eq!(images.version(), Some("0.3.0"));
        assert_eq!(images.implementation(), FirmwareImpl::C);

        let mut other = a.clone();
        other[10] = 0;
        let changed = |name: &str| -> Option<&[u8]> {
            if name.ends_with("firmware.bin") {
                Some(&other)
            } else {
                files(name)
            }
        };
        assert!(FirmwareImages::from_bundled(json.as_bytes(), DEFAULT_BOARD, &changed).is_err());

        let missing = |name: &str| -> Option<&[u8]> {
            if name.ends_with("firmware.bin") {
                None
            } else {
                files(name)
            }
        };
        let err =
            FirmwareImages::from_bundled(json.as_bytes(), DEFAULT_BOARD, &missing).unwrap_err();
        assert!(err.to_string().contains("does not contain"), "{err}");
    }

    #[test]
    fn rejects_bad_magic_and_oversize() {
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        let l = layout();

        let mut nb = b.clone();
        nb[0] = 0x00;
        assert!(check_images(&l, &nb, &p, &a).is_err());

        let mut na = a.clone();
        na[0] = 0x7F;
        assert!(check_images(&l, &b, &p, &na).is_err());

        assert!(check_images(&l, &b, &p, &good_app(0x18_0000)).is_ok());
        assert!(check_images(&l, &b, &p, &good_app(0x18_0001)).is_err());

        let mut big_boot = vec![0xE9u8; 0x7000];
        assert!(check_images(&l, &big_boot, &p, &a).is_ok());
        big_boot.push(0);
        assert!(check_images(&l, &big_boot, &p, &a).is_err());

        assert!(check_images(&l, &b, &[0u8; 64], &a).is_err());
        assert!(check_images(&l, &[], &p, &a).is_err());
    }

    /// An app image for another chip family is refused, with a sentence that names both chips.
    #[test]
    fn an_app_image_for_another_chip_is_refused() {
        let (b, p) = (good_bootloader(), good_partitions());
        let l = layout();

        let mut s3 = good_app(4096);
        set_chip_id(&mut s3, 0x0009); // ESP32-S3
        let msg = check_images(&l, &b, &p, &s3).unwrap_err().to_string();
        assert!(
            msg.contains("built for chip id 0x0009 (esp32s3)")
                && msg.contains("esp32 (chip id 0x0000)"),
            "{msg}"
        );

        // A chip id this build does not know is still not an ESP32.
        let mut unknown = good_app(4096);
        set_chip_id(&mut unknown, 0x1234);
        let msg = check_images(&l, &b, &p, &unknown).unwrap_err().to_string();
        assert!(msg.contains("chip id 0x1234"), "{msg}");

        // An image too short to have a header.
        assert!(check_images(&l, &b, &p, &[IMAGE_MAGIC; 8]).is_err());
        assert!(check_images(&l, &b, &p, &good_app(4096)).is_ok());
    }

    fn merged(app_len: usize) -> Vec<u8> {
        let mut m = vec![0xFFu8; 0x10000 + app_len];
        let b = good_bootloader();
        m[0x1000..0x1000 + b.len()].copy_from_slice(&b);
        let p = good_partitions();
        m[0x8000..0x8000 + p.len()].copy_from_slice(&p);
        // junk over NVS and phy_init: must never reach the plan
        m[0x9000..0x10000].fill(0xAB);
        m[0x10000..].copy_from_slice(&good_app(app_len));
        m
    }

    #[test]
    fn merged_image_is_split_and_ignores_the_nvs_range() {
        let images = FirmwareImages::from_merged(&merged(0x1000), DEFAULT_BOARD).unwrap();
        assert_eq!(images.source(), ImageSource::MergedFile);
        assert_eq!(images.data(ImageKind::Bootloader).len(), 0x7000);
        assert_eq!(images.data(ImageKind::PartitionTable).len(), 0x1000);
        assert_eq!(images.data(ImageKind::App).len(), 0x1000);
        assert!(!images
            .data(ImageKind::App)
            .iter()
            .chain(images.data(ImageKind::PartitionTable))
            .any(|&b| b == 0xAB));
    }

    #[test]
    fn merged_image_rejects_wrong_shapes() {
        assert!(FirmwareImages::from_merged(&[0xFF; 0x8000], DEFAULT_BOARD).is_err());
        let mut not_at_zero = merged(0x1000);
        not_at_zero[0x100] = 0xE9;
        assert!(FirmwareImages::from_merged(&not_at_zero, DEFAULT_BOARD).is_err());
        assert!(FirmwareImages::from_merged(&merged(0x18_0001), DEFAULT_BOARD).is_err());
        assert!(FirmwareImages::from_merged(&merged(0x18_0000), DEFAULT_BOARD).is_ok());
    }

    #[test]
    fn from_path_reads_a_merged_file() {
        let tmp = TempDir::new();
        let file = tmp.0.join("merged.bin");
        fs::write(&file, merged(0x2000)).unwrap();
        let images = FirmwareImages::from_path(&file, DEFAULT_BOARD).unwrap();
        assert_eq!(images.source(), ImageSource::MergedFile);
        assert!(FirmwareImages::from_path(&tmp.0.join("missing.bin"), DEFAULT_BOARD).is_err());
    }

    #[test]
    fn an_unknown_board_is_refused_before_any_file_is_read() {
        let tmp = TempDir::new();
        let err = FirmwareImages::from_dir(&tmp.0, "nope-board").unwrap_err();
        assert_eq!(err.kind(), "unknown-board");
        assert_eq!(
            FirmwareImages::from_merged(&merged(0x1000), "nope-board")
                .unwrap_err()
                .kind(),
            "unknown-board"
        );
    }
}
