//! Validation errors: one sentence each, tagged with the rule of `docs/BOARDS.md` it comes from.

use std::fmt;

/// The validation rules of `docs/V2-DESIGN.md` section 5.3 (numbers 1 to 10), plus file access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rule {
    /// A file could not be read or is missing (no rule number).
    Files,
    /// 1: `id` matches the folder and `[a-z0-9-]{3,32}`; ids are unique.
    Id,
    /// 2: `schema == 1`, required fields present, unknown fields rejected.
    Schema,
    /// 3: the chip family has Bluetooth Classic and the board says so.
    Chip,
    /// 4: the flash method is known and `min_size` holds the partitions.
    Flash,
    /// 5: `partitions.csv` is sound: no overlap, app and protected partitions exist, `nvs` exists.
    Partitions,
    /// 6: USB VID and PID are non-zero and unique within the board.
    Usb,
    /// 7: the link pins are valid GPIOs for the family.
    Link,
    /// 8: the firmware crate is known and has the listed features.
    Firmware,
    /// 9: the status LED and the boot button are usable GPIOs.
    Pins,
    /// 10: while the C firmware exists, its `partitions.csv` is the board's.
    CsvMirror,
}

impl Rule {
    /// Rule number of the design (0 for file access).
    pub const fn number(self) -> u8 {
        match self {
            Rule::Files => 0,
            Rule::Id => 1,
            Rule::Schema => 2,
            Rule::Chip => 3,
            Rule::Flash => 4,
            Rule::Partitions => 5,
            Rule::Usb => 6,
            Rule::Link => 7,
            Rule::Firmware => 8,
            Rule::Pins => 9,
            Rule::CsvMirror => 10,
        }
    }

    /// Short name for messages.
    pub const fn name(self) -> &'static str {
        match self {
            Rule::Files => "files",
            Rule::Id => "id",
            Rule::Schema => "schema",
            Rule::Chip => "chip",
            Rule::Flash => "flash",
            Rule::Partitions => "partitions",
            Rule::Usb => "usb",
            Rule::Link => "link",
            Rule::Firmware => "firmware",
            Rule::Pins => "pins",
            Rule::CsvMirror => "csv-mirror",
        }
    }
}

/// One validation failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardError {
    /// Folder name of the board (`esp32-devkit`), or the folder that failed to load.
    pub board: String,
    /// Which rule failed.
    pub rule: Rule,
    /// What is wrong and how to fix it, as one sentence.
    pub message: String,
}

impl BoardError {
    pub(crate) fn new(board: &str, rule: Rule, message: impl Into<String>) -> Self {
        BoardError {
            board: board.to_owned(),
            rule,
            message: message.into(),
        }
    }
}

impl fmt::Display for BoardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: rule {} ({}): {}",
            self.board,
            self.rule.number(),
            self.rule.name(),
            self.message
        )
    }
}

impl std::error::Error for BoardError {}

/// All failures of one load, in a form that prints one per line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardErrors(pub Vec<BoardError>);

impl fmt::Display for BoardErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for BoardErrors {}
