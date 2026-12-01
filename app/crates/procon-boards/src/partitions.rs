//! Reader for the ESP-IDF partition table CSV (`partitions.csv`).
//!
//! Supports the subset the project uses and explains every problem with its line number: columns
//! `Name, Type, SubType, Offset, Size[, Flags]`, `#` comments, hex or decimal numbers, `K`/`M`
//! suffixes. Offsets are required (no auto placement): a board must say where its partitions are.

/// A half-open flash range `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Region {
    /// First byte.
    pub start: u32,
    /// One past the last byte.
    pub end: u32,
}

impl Region {
    /// Range from an offset and a length (saturating at `u32::MAX`).
    pub const fn new(offset: u32, len: u32) -> Region {
        Region {
            start: offset,
            end: offset.saturating_add(len),
        }
    }

    /// True when the two ranges share at least one byte.
    pub const fn overlaps(self, other: Region) -> bool {
        self.start < other.end && other.start < self.end
    }

    /// Length in bytes.
    pub const fn len(self) -> u32 {
        self.end - self.start
    }

    /// True for an empty range.
    pub const fn is_empty(self) -> bool {
        self.end == self.start
    }
}

/// One row of the table.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub struct Partition {
    /// Name (at most 15 characters).
    pub name: String,
    /// `app` or `data`.
    pub kind: String,
    /// Subtype name (`factory`, `nvs`, `phy`, ...), lowercase.
    pub subtype: String,
    /// Flash offset.
    pub offset: u32,
    /// Size in bytes.
    pub size: u32,
}

impl Partition {
    /// The flash range of the partition.
    pub const fn region(&self) -> Region {
        Region::new(self.offset, self.size)
    }

    /// True for the NVS partition (`data`, `nvs`).
    pub fn is_nvs(&self) -> bool {
        self.kind == "data" && self.subtype == "nvs"
    }
}

/// Parse the CSV. The error names the line.
pub fn parse(csv: &str) -> Result<Vec<Partition>, String> {
    let mut out: Vec<Partition> = Vec::new();
    for (index, raw) in csv.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        let at = |msg: String| format!("partitions.csv line {line_no}: {msg}");
        if cols.len() < 5 {
            return Err(at(format!(
                "expected Name, Type, SubType, Offset, Size, found {} column(s)",
                cols.len()
            )));
        }
        let name = cols[0];
        if name.is_empty() || name.len() > 15 {
            return Err(at(format!(
                "partition name {name:?} must be 1 to 15 characters"
            )));
        }
        if out.iter().any(|p| p.name == name) {
            return Err(at(format!("partition name {name:?} is used twice")));
        }
        let kind = match cols[1].to_ascii_lowercase().as_str() {
            "app" | "0" | "0x00" | "0x0" => "app",
            "data" | "1" | "0x01" | "0x1" => "data",
            other => {
                return Err(at(format!(
                    "type {other:?} is not app or data (custom types are not used by this project)"
                )))
            }
        };
        let subtype = cols[2].to_ascii_lowercase();
        if subtype.is_empty() {
            return Err(at("subtype is empty".into()));
        }
        if cols[3].is_empty() {
            return Err(at(format!(
                "partition {name:?} has no offset: write it explicitly (a board states where its partitions are)"
            )));
        }
        let offset = number(cols[3]).map_err(|e| at(format!("offset {:?}: {e}", cols[3])))?;
        let size = number(cols[4]).map_err(|e| at(format!("size {:?}: {e}", cols[4])))?;
        if size == 0 {
            return Err(at(format!("partition {name:?} has size 0")));
        }
        out.push(Partition {
            name: name.to_owned(),
            kind: kind.to_owned(),
            subtype,
            offset,
            size,
        });
    }
    if out.is_empty() {
        return Err("partitions.csv has no partitions".into());
    }
    Ok(out)
}

/// `0x9000`, `36864`, `24k`, `1M`.
fn number(text: &str) -> Result<u32, String> {
    let lower = text.to_ascii_lowercase();
    let (digits, mult) = if let Some(d) = lower.strip_suffix('k') {
        (d, 1024u64)
    } else if let Some(d) = lower.strip_suffix('m') {
        (d, 1024 * 1024)
    } else {
        (lower.as_str(), 1)
    };
    let value = match digits.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => digits.parse::<u64>(),
    }
    .map_err(|_| "not a number (use 0x1000, 4096, 4k or 1M)".to_owned())?;
    value
        .checked_mul(mult)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| "does not fit in 32 bits".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_bridge_table() {
        let parts = parse(
            "# Name, Type, SubType, Offset, Size, Flags\n\
             nvs,      data, nvs,     0x9000,  0x6000,\n\
             phy_init, data, phy,     0xf000,  0x1000,\n\
             factory,  app,  factory, 0x10000, 0x180000,\n",
        )
        .unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].name, "nvs");
        assert!(parts[0].is_nvs());
        assert_eq!(parts[2].region(), Region::new(0x10000, 0x18_0000));
    }

    #[test]
    fn accepts_suffixes_decimal_and_numeric_types() {
        let parts = parse("a, 1, nvs, 36864, 24K\nb, 0, factory, 0x10000, 1M\n").unwrap();
        assert_eq!((parts[0].offset, parts[0].size), (0x9000, 0x6000));
        assert_eq!(parts[1].kind, "app");
        assert_eq!(parts[1].size, 0x10_0000);
    }

    #[test]
    fn errors_name_the_line() {
        assert!(parse("nvs, data, nvs, 0x9000\n")
            .unwrap_err()
            .starts_with("partitions.csv line 1: expected"));
        assert!(parse("\n# c\nnvs, data, nvs, , 0x6000\n")
            .unwrap_err()
            .contains("line 3: partition \"nvs\" has no offset"));
        assert!(parse("nvs, blob, nvs, 0x9000, 0x6000\n")
            .unwrap_err()
            .contains("is not app or data"));
        assert!(parse("nvs, data, nvs, 0xZZ, 0x6000\n")
            .unwrap_err()
            .contains("not a number"));
        assert!(parse("nvs, data, nvs, 0x9000, 0\n")
            .unwrap_err()
            .contains("size 0"));
        assert!(
            parse("n, data, nvs, 0x9000, 0x6000\nn, data, phy, 0xf000, 0x1000\n")
                .unwrap_err()
                .contains("used twice")
        );
        assert!(parse("abcdefghijklmnop, data, nvs, 0x9000, 0x6000\n")
            .unwrap_err()
            .contains("1 to 15 characters"));
        assert!(parse("# only a comment\n").is_err());
        assert!(parse("a, data, nvs, 0x100000000, 1\n")
            .unwrap_err()
            .contains("32 bits"));
    }

    #[test]
    fn regions_overlap_only_when_they_share_a_byte() {
        let a = Region::new(0x1000, 0x1000);
        assert!(a.overlaps(Region::new(0x1FFF, 2)));
        assert!(!a.overlaps(Region::new(0x2000, 2)));
        assert_eq!(a.len(), 0x1000);
        assert!(!a.is_empty());
    }
}
