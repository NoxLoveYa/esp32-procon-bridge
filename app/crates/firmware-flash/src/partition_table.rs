//! Reader for the binary partition table (`partitions.bin`), used to check that the table about to
//! be written agrees with the fixed layout (NVS where we protect it, the app fits `factory`).

use crate::error::FlashError;
use crate::layout::{APP_OFFSET, MIN_FLASH_SIZE, NVS_OFFSET, NVS_SIZE, PARTITION_ENTRY_MAGIC};

const ENTRY_LEN: usize = 32;
const MD5_MAGIC: [u8; 2] = [0xEB, 0xEB];
const TYPE_APP: u8 = 0x00;
const TYPE_DATA: u8 = 0x01;
const SUBTYPE_APP_FACTORY: u8 = 0x00;
const SUBTYPE_DATA_NVS: u8 = 0x02;

/// One entry of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionEntry {
    /// Partition type (0 app, 1 data).
    pub kind: u8,
    /// Partition subtype.
    pub subtype: u8,
    /// Flash offset.
    pub offset: u32,
    /// Size in bytes.
    pub size: u32,
    /// Name, for messages.
    pub label: String,
}

/// Parse the entries up to the MD5 marker or the first erased entry.
pub fn parse(bytes: &[u8]) -> Result<Vec<PartitionEntry>, FlashError> {
    let mut entries = Vec::new();
    for chunk in bytes.as_chunks::<ENTRY_LEN>().0 {
        if chunk.iter().all(|&b| b == 0xFF) || chunk[..2] == MD5_MAGIC {
            break;
        }
        if chunk[..2] != PARTITION_ENTRY_MAGIC {
            return Err(FlashError::BadImage(
                "partitions.bin is not a partition table (bad entry magic)".into(),
            ));
        }
        let label_raw = &chunk[12..28];
        let label_end = label_raw.iter().position(|&b| b == 0).unwrap_or(16);
        entries.push(PartitionEntry {
            kind: chunk[2],
            subtype: chunk[3],
            offset: u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            size: u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
            label: String::from_utf8_lossy(&label_raw[..label_end]).into_owned(),
        });
    }
    if entries.is_empty() {
        return Err(FlashError::BadImage("partitions.bin has no entries".into()));
    }
    Ok(entries)
}

/// The table must keep `nvs` at 0x9000 (0x6000) and `factory` at 0x10000 with room for the app.
pub fn check_layout(table: &[u8], app_len: usize) -> Result<(), FlashError> {
    let entries = parse(table)?;
    let nvs = entries
        .iter()
        .find(|e| e.kind == TYPE_DATA && e.subtype == SUBTYPE_DATA_NVS)
        .ok_or_else(|| FlashError::BadImage("partition table has no nvs partition".into()))?;
    if nvs.offset != NVS_OFFSET || nvs.size != NVS_SIZE {
        return Err(FlashError::BadImage(format!(
            "partition table puts nvs at {:#x} (size {:#x}), expected {:#x} (size {:#x}): \
             the pairing would not be protected",
            nvs.offset, nvs.size, NVS_OFFSET, NVS_SIZE
        )));
    }
    let factory = entries
        .iter()
        .find(|e| e.kind == TYPE_APP && e.subtype == SUBTYPE_APP_FACTORY)
        .ok_or_else(|| FlashError::BadImage("partition table has no factory app".into()))?;
    if factory.offset != APP_OFFSET {
        return Err(FlashError::BadImage(format!(
            "partition table puts factory at {:#x}, expected {:#x}",
            factory.offset, APP_OFFSET
        )));
    }
    if u64::from(factory.offset) + u64::from(factory.size) > u64::from(MIN_FLASH_SIZE) {
        return Err(FlashError::BadImage(
            "factory partition does not fit in 4 MB".into(),
        ));
    }
    if app_len as u64 > u64::from(factory.size) {
        return Err(FlashError::BadImage(format!(
            "app image is {app_len} bytes, the factory partition holds {}",
            factory.size
        )));
    }
    Ok(())
}

/// Build a table in tests: `(type, subtype, offset, size, label)`.
#[cfg(test)]
pub(crate) fn build_for_test(entries: &[(u8, u8, u32, u32, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for &(kind, subtype, offset, size, label) in entries {
        let mut e = [0u8; ENTRY_LEN];
        e[..2].copy_from_slice(&PARTITION_ENTRY_MAGIC);
        e[2] = kind;
        e[3] = subtype;
        e[4..8].copy_from_slice(&offset.to_le_bytes());
        e[8..12].copy_from_slice(&size.to_le_bytes());
        e[12..12 + label.len()].copy_from_slice(label.as_bytes());
        out.extend_from_slice(&e);
    }
    let mut md5 = [0xFFu8; ENTRY_LEN];
    md5[..2].copy_from_slice(&MD5_MAGIC);
    out.extend_from_slice(&md5);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge_table() -> Vec<u8> {
        build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (1, 1, 0xF000, 0x1000, "phy_init"),
            (0, 0, 0x10000, 0x18_0000, "factory"),
        ])
    }

    #[test]
    fn parses_entries_and_stops_at_md5_marker() {
        let entries = parse(&bridge_table()).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].label, "nvs");
        assert_eq!(entries[2].offset, 0x10000);
    }

    #[test]
    fn accepts_the_bridge_layout() {
        check_layout(&bridge_table(), 0x1000).unwrap();
        check_layout(&bridge_table(), 0x18_0000).unwrap();
    }

    #[test]
    fn rejects_an_app_larger_than_factory() {
        let err = check_layout(&bridge_table(), 0x18_0001).unwrap_err();
        assert_eq!(err.kind(), "bad-image");
    }

    #[test]
    fn rejects_a_moved_nvs() {
        let table = build_for_test(&[
            (1, 2, 0xA000, 0x6000, "nvs"),
            (0, 0, 0x10000, 0x18_0000, "factory"),
        ]);
        assert!(check_layout(&table, 1).is_err());
    }

    #[test]
    fn rejects_a_moved_factory_and_a_missing_nvs() {
        let moved = build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (0, 0, 0x20000, 0x10_0000, "factory"),
        ]);
        assert!(check_layout(&moved, 1).is_err());
        let no_nvs = build_for_test(&[(0, 0, 0x10000, 0x18_0000, "factory")]);
        assert!(check_layout(&no_nvs, 1).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(&[0u8; 64]).is_err());
        assert!(parse(&[0xFF; 64]).is_err());
        assert!(parse(&[]).is_err());
    }
}
