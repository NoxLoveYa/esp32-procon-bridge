//! Firmware images in memory, from the three places the app gets them:
//!
//! - bundled: bytes embedded in the exe plus their `manifest.json`;
//! - a folder: a PlatformIO build folder (`firmware/.pio/build/esp32dev`) or a staged folder, with
//!   or without `manifest.json`;
//! - one merged image written at 0x0 (`esptool merge_bin`).
//!
//! Every constructor runs the image checks, so a bad file fails when it is picked, before the
//! bridge is stopped for a flash.

use std::fs;
use std::path::Path;

use crate::error::FlashError;
use crate::layout::{
    ImageKind, APP_MAX_SIZE, APP_OFFSET, BOOTLOADER_MAX_SIZE, BOOTLOADER_OFFSET, IMAGE_MAGIC,
    NVS_OFFSET, PARTITION_ENTRY_MAGIC, PARTITION_TABLE_OFFSET, PARTITION_TABLE_SIZE,
};
use crate::manifest::Manifest;
use crate::partition_table;

/// Where the images came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSource {
    /// Embedded in the app.
    Bundled,
    /// A folder with the three `.bin` files.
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

/// The three images of one firmware build, checked.
#[derive(Debug, Clone)]
pub struct FirmwareImages {
    source: ImageSource,
    version: Option<String>,
    git: Option<String>,
    bootloader: Vec<u8>,
    partitions: Vec<u8>,
    app: Vec<u8>,
}

impl FirmwareImages {
    /// Bundled images: the manifest must match the bytes (sha256) and the fixed layout.
    pub fn from_bundled(
        manifest_json: &[u8],
        bootloader: &[u8],
        partitions: &[u8],
        app: &[u8],
    ) -> Result<Self, FlashError> {
        let manifest = Manifest::parse(manifest_json)?;
        manifest.verify_image(ImageKind::Bootloader, bootloader)?;
        manifest.verify_image(ImageKind::PartitionTable, partitions)?;
        manifest.verify_image(ImageKind::App, app)?;
        Self::new(
            ImageSource::Bundled,
            Some(manifest.version),
            Some(manifest.git),
            bootloader.to_vec(),
            partitions.to_vec(),
            app.to_vec(),
        )
    }

    /// A folder with `bootloader.bin`, `partitions.bin`, `firmware.bin`. When it also holds a
    /// `manifest.json`, the files are verified against it and the version is taken from it.
    pub fn from_dir(dir: &Path) -> Result<Self, FlashError> {
        let read = |name: &str| {
            let path = dir.join(name);
            fs::read(&path).map_err(|source| FlashError::ReadFile { path, source })
        };
        let bootloader = read(ImageKind::Bootloader.file())?;
        let partitions = read(ImageKind::PartitionTable.file())?;
        let app = read(ImageKind::App.file())?;

        let manifest_path = dir.join("manifest.json");
        if manifest_path.is_file() {
            let json = fs::read(&manifest_path).map_err(|source| FlashError::ReadFile {
                path: manifest_path,
                source,
            })?;
            let manifest = Manifest::parse(&json)?;
            manifest.verify_image(ImageKind::Bootloader, &bootloader)?;
            manifest.verify_image(ImageKind::PartitionTable, &partitions)?;
            manifest.verify_image(ImageKind::App, &app)?;
            return Self::new(
                ImageSource::Folder,
                Some(manifest.version),
                Some(manifest.git),
                bootloader,
                partitions,
                app,
            );
        }
        Self::new(ImageSource::Folder, None, None, bootloader, partitions, app)
    }

    /// One merged image that starts at flash address 0.
    ///
    /// Only the bootloader, the partition table and the app are taken from it. Whatever it holds
    /// over `nvs` (0x9000..0xF000) and `phy_init` is ignored, so a merged image keeps the pairing
    /// like the split images do.
    pub fn from_merged(image: &[u8]) -> Result<Self, FlashError> {
        let bad = |msg: &str| Err(FlashError::BadImage(format!("merged image: {msg}")));
        let app_start = APP_OFFSET as usize;
        if image.len() <= app_start {
            return bad("too short, it must contain the app at 0x10000");
        }
        if image.len() > (APP_OFFSET + APP_MAX_SIZE) as usize {
            return bad("larger than the factory partition ends (0x190000)");
        }
        if image[..BOOTLOADER_OFFSET as usize]
            .iter()
            .any(|&b| b != 0xFF)
        {
            return bad("data below 0x1000 (the image must start at flash address 0)");
        }
        let boot_end = PARTITION_TABLE_OFFSET as usize;
        let table_end = NVS_OFFSET as usize;
        Self::new(
            ImageSource::MergedFile,
            None,
            None,
            image[BOOTLOADER_OFFSET as usize..boot_end].to_vec(),
            image[boot_end..table_end].to_vec(),
            image[app_start..].to_vec(),
        )
    }

    /// A folder (three files, optional manifest) or one merged image file.
    pub fn from_path(path: &Path) -> Result<Self, FlashError> {
        if path.is_dir() {
            return Self::from_dir(path);
        }
        let bytes = fs::read(path).map_err(|source| FlashError::ReadFile {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_merged(&bytes)
    }

    fn new(
        source: ImageSource,
        version: Option<String>,
        git: Option<String>,
        bootloader: Vec<u8>,
        partitions: Vec<u8>,
        app: Vec<u8>,
    ) -> Result<Self, FlashError> {
        check_images(&bootloader, &partitions, &app)?;
        Ok(FirmwareImages {
            source,
            version,
            git,
            bootloader,
            partitions,
            app,
        })
    }

    /// Where the images came from.
    pub fn source(&self) -> ImageSource {
        self.source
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

/// Checks that hold for every source: magic bytes, region sizes, and a partition table that keeps
/// `nvs` and `factory` where the plan expects them.
fn check_images(bootloader: &[u8], partitions: &[u8], app: &[u8]) -> Result<(), FlashError> {
    let bad = |msg: String| Err(FlashError::BadImage(msg));
    if bootloader.first() != Some(&IMAGE_MAGIC) {
        return bad("bootloader.bin does not start with 0xE9".into());
    }
    if bootloader.len() > BOOTLOADER_MAX_SIZE as usize {
        return bad(format!(
            "bootloader.bin is {} bytes, the room before the partition table is {BOOTLOADER_MAX_SIZE}",
            bootloader.len()
        ));
    }
    if partitions.len() < 2 || partitions[..2] != PARTITION_ENTRY_MAGIC {
        return bad("partitions.bin is not a partition table".into());
    }
    if partitions.len() > PARTITION_TABLE_SIZE as usize {
        return bad(format!(
            "partitions.bin is {} bytes, the table holds {PARTITION_TABLE_SIZE}",
            partitions.len()
        ));
    }
    if app.first() != Some(&IMAGE_MAGIC) {
        return bad("firmware.bin does not start with 0xE9".into());
    }
    if app.len() > APP_MAX_SIZE as usize {
        return bad(format!(
            "firmware.bin is {} bytes, the factory partition holds {APP_MAX_SIZE} ({:#x})",
            app.len(),
            APP_MAX_SIZE
        ));
    }
    partition_table::check_layout(partitions, app.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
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
        a
    }

    pub(crate) fn good_images() -> FirmwareImages {
        FirmwareImages::new(
            ImageSource::Folder,
            Some("0.2.0".into()),
            None,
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

    fn write_split(dir: &Path, boot: &[u8], parts: &[u8], app: &[u8]) {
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
        let images = FirmwareImages::from_dir(&tmp.0).unwrap();
        assert_eq!(images.version(), None);
        assert_eq!(images.source(), ImageSource::Folder);
        assert_eq!(images.data(ImageKind::App).len(), 4096);
        // from_path reaches the same code for a folder
        assert!(FirmwareImages::from_path(&tmp.0).is_ok());
    }

    #[test]
    fn folder_with_manifest_is_verified() {
        let tmp = TempDir::new();
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        write_split(&tmp.0, &b, &p, &a);
        let manifest = sample(&b, &p, &a);
        fs::write(
            tmp.0.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let images = FirmwareImages::from_dir(&tmp.0).unwrap();
        assert_eq!(images.version(), Some("0.2.0"));
        assert_eq!(images.git(), Some("abc1234"));

        // A file changed after staging no longer matches.
        let mut changed = a.clone();
        changed[100] ^= 1;
        fs::write(tmp.0.join("firmware.bin"), changed).unwrap();
        let err = FirmwareImages::from_dir(&tmp.0).unwrap_err();
        assert_eq!(err.kind(), "bad-image");
    }

    #[test]
    fn missing_file_names_the_file() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("bootloader.bin"), good_bootloader()).unwrap();
        let err = FirmwareImages::from_dir(&tmp.0).unwrap_err();
        assert_eq!(err.kind(), "read-file");
        assert!(err.to_string().contains("partitions.bin"));
    }

    #[test]
    fn bundled_checks_hashes() {
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));
        let json = serde_json::to_vec(&sample(&b, &p, &a)).unwrap();
        let images = FirmwareImages::from_bundled(&json, &b, &p, &a).unwrap();
        assert_eq!(images.source(), ImageSource::Bundled);
        assert_eq!(images.version(), Some("0.2.0"));
        let mut other = a.clone();
        other[10] = 0;
        assert!(FirmwareImages::from_bundled(&json, &b, &p, &other).is_err());
    }

    #[test]
    fn rejects_bad_magic_and_oversize() {
        let (b, p, a) = (good_bootloader(), good_partitions(), good_app(4096));

        let mut nb = b.clone();
        nb[0] = 0x00;
        assert!(check_images(&nb, &p, &a).is_err());

        let mut na = a.clone();
        na[0] = 0x7F;
        assert!(check_images(&b, &p, &na).is_err());

        assert!(check_images(&b, &p, &good_app(0x18_0000)).is_ok());
        assert!(check_images(&b, &p, &good_app(0x18_0001)).is_err());

        let mut big_boot = vec![0xE9u8; BOOTLOADER_MAX_SIZE as usize];
        assert!(check_images(&big_boot, &p, &a).is_ok());
        big_boot.push(0);
        assert!(check_images(&big_boot, &p, &a).is_err());

        assert!(check_images(&b, &[0u8; 64], &a).is_err());
        assert!(check_images(&[], &p, &a).is_err());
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
        let images = FirmwareImages::from_merged(&merged(0x1000)).unwrap();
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
        assert!(FirmwareImages::from_merged(&[0xFF; 0x8000]).is_err());
        let mut not_at_zero = merged(0x1000);
        not_at_zero[0x100] = 0xE9;
        assert!(FirmwareImages::from_merged(&not_at_zero).is_err());
        assert!(FirmwareImages::from_merged(&merged(0x18_0001)).is_err());
        assert!(FirmwareImages::from_merged(&merged(0x18_0000)).is_ok());
    }

    #[test]
    fn from_path_reads_a_merged_file() {
        let tmp = TempDir::new();
        let file = tmp.0.join("merged.bin");
        fs::write(&file, merged(0x2000)).unwrap();
        let images = FirmwareImages::from_path(&file).unwrap();
        assert_eq!(images.source(), ImageSource::MergedFile);
        assert!(FirmwareImages::from_path(&tmp.0.join("missing.bin")).is_err());
    }
}
