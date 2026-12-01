//! Reader for the binary partition table (`partitions.bin`), used to check that the table about to
//! be written agrees with the fixed layout (NVS where we protect it, the app fits `factory`).

use crate::error::FlashError;
use crate::layout::{BoardLayout, PARTITION_ENTRY_MAGIC};

const ENTRY_LEN: usize = 32;
const MD5_MAGIC: [u8; 2] = [0xEB, 0xEB];
const TYPE_APP: u8 = 0x00;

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

/// The table must keep every protected partition of the board (`nvs`, `phy_init`) where the board
/// file says, and the app partition at the board's offset with room for the app.
pub fn check_layout(table: &[u8], app_len: usize, layout: &BoardLayout) -> Result<(), FlashError> {
    let entries = parse(table)?;
    let bad = |msg: String| Err(FlashError::BadImage(msg));
    for (name, region) in layout.protected() {
        let Some(entry) = entries.iter().find(|e| &e.label == name) else {
            return bad(format!(
                "partition table has no {name} partition, board {:?} keeps it at {:#x}",
                layout.id(),
                region.start
            ));
        };
        if entry.offset != region.start || entry.size != region.len() {
            let why = if name == layout.nvs_name() {
                ": the pairing would not be protected"
            } else {
                ""
            };
            return bad(format!(
                "partition table puts {name} at {:#x} (size {:#x}), board {:?} expects {:#x} (size {:#x}){why}",
                entry.offset,
                entry.size,
                layout.id(),
                region.start,
                region.len()
            ));
        }
    }
    let app_name = layout.app_name();
    let Some(app) = entries.iter().find(|e| e.label == app_name) else {
        return bad(format!("partition table has no {app_name} app partition"));
    };
    let region = layout.region(crate::layout::ImageKind::App);
    if app.kind != TYPE_APP || app.offset != region.start {
        return bad(format!(
            "partition table puts {app_name} at {:#x}, board {:?} expects the app at {:#x}",
            app.offset,
            layout.id(),
            region.start
        ));
    }
    if u64::from(app.offset) + u64::from(app.size) > u64::from(layout.min_flash()) {
        return bad(format!(
            "{app_name} partition does not fit in {}",
            layout.board().flash.min_size
        ));
    }
    if app_len as u64 > u64::from(app.size) {
        return bad(format!(
            "app image is {app_len} bytes, the {app_name} partition holds {}",
            app.size
        ));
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

    fn layout() -> BoardLayout {
        BoardLayout::for_board("esp32-devkit").unwrap()
    }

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
        check_layout(&bridge_table(), 0x1000, &layout()).unwrap();
        check_layout(&bridge_table(), 0x18_0000, &layout()).unwrap();
    }

    #[test]
    fn rejects_an_app_larger_than_factory() {
        let err = check_layout(&bridge_table(), 0x18_0001, &layout()).unwrap_err();
        assert_eq!(err.kind(), "bad-image");
    }

    #[test]
    fn rejects_a_moved_nvs_and_a_moved_phy_init() {
        let table = build_for_test(&[
            (1, 2, 0xA000, 0x6000, "nvs"),
            (1, 1, 0xF000, 0x1000, "phy_init"),
            (0, 0, 0x10000, 0x18_0000, "factory"),
        ]);
        let err = check_layout(&table, 1, &layout()).unwrap_err();
        assert!(
            err.to_string().contains("pairing would not be protected"),
            "{err}"
        );

        let table = build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (1, 1, 0xE000, 0x1000, "phy_init"),
            (0, 0, 0x10000, 0x18_0000, "factory"),
        ]);
        assert!(check_layout(&table, 1, &layout()).is_err());
    }

    #[test]
    fn rejects_a_moved_factory_and_a_missing_partition() {
        let moved = build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (1, 1, 0xF000, 0x1000, "phy_init"),
            (0, 0, 0x20000, 0x10_0000, "factory"),
        ]);
        assert!(check_layout(&moved, 1, &layout()).is_err());
        let no_nvs = build_for_test(&[
            (1, 1, 0xF000, 0x1000, "phy_init"),
            (0, 0, 0x10000, 0x18_0000, "factory"),
        ]);
        let err = check_layout(&no_nvs, 1, &layout()).unwrap_err();
        assert!(err.to_string().contains("no nvs partition"), "{err}");
        let no_app = build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (1, 1, 0xF000, 0x1000, "phy_init"),
        ]);
        assert!(check_layout(&no_app, 1, &layout()).is_err());
    }

    #[test]
    fn a_data_partition_named_like_the_app_is_not_the_app() {
        let table = build_for_test(&[
            (1, 2, 0x9000, 0x6000, "nvs"),
            (1, 1, 0xF000, 0x1000, "phy_init"),
            (1, 0x81, 0x10000, 0x18_0000, "factory"),
        ]);
        assert!(check_layout(&table, 1, &layout()).is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(&[0u8; 64]).is_err());
        assert!(parse(&[0xFF; 64]).is_err());
        assert!(parse(&[]).is_err());
    }
}
