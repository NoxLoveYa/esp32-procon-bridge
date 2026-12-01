//! Per-board validation: rules 1 to 7 and 9 of `docs/V2-DESIGN.md` 5.3 (the rules that need only
//! the board folder). Rules 8 and 10 and id uniqueness need the whole repository and live in
//! [`crate::registry`].

use std::path::Path;

use crate::chips::{self, gpio_problem};
use crate::error::{BoardError, Rule};
use crate::partitions::{self, Partition, Region};
use crate::schema::{Board, SCHEMA_VERSION};

/// Folder and id of the commented template: the only id that may start with `_`.
pub const TEMPLATE_ID: &str = "_template";
/// Flash methods the app implements.
pub const KNOWN_FLASH_METHODS: &[&str] = &["espflash"];
/// Platform crates a board can name. `procon-firmware` is the ESP-IDF firmware.
pub const KNOWN_FIRMWARE_CRATES: &[&str] = &["procon-firmware"];
/// Room reserved for the partition table (one sector).
pub const PARTITION_TABLE_SIZE: u32 = 0x1000;
/// Erase granularity: partitions and the table sit on it.
pub const SECTOR: u32 = 0x1000;
/// ESP-IDF aligns application partitions to 64 KB.
pub const APP_ALIGN: u32 = 0x1_0000;

/// True for `[a-z0-9-]{3,32}`.
pub fn id_is_valid(id: &str) -> bool {
    (3..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

struct Ctx<'a> {
    folder: &'a str,
    errors: Vec<BoardError>,
}

impl Ctx<'_> {
    fn fail(&mut self, rule: Rule, message: impl Into<String>) {
        self.errors
            .push(BoardError::new(self.folder, rule, message));
    }
}

impl Board {
    /// Parse and validate one board.
    ///
    /// `folder` is the folder name the file came from; `read` returns a file of that folder by
    /// name (`partitions.csv`). The folder `_template` is validated for shape only: it has no
    /// partition table to read.
    ///
    /// # Errors
    ///
    /// Every violated rule, each as one sentence.
    pub fn parse(
        folder: &str,
        board_toml: &str,
        read: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Board, Vec<BoardError>> {
        let mut board: Board = toml::from_str(board_toml).map_err(|e| {
            vec![BoardError::new(
                folder,
                Rule::Schema,
                format!("board.toml is not valid: {}", e.to_string().trim_end()),
            )]
        })?;
        let template = folder == TEMPLATE_ID;
        let mut ctx = Ctx {
            folder,
            errors: Vec::new(),
        };
        board.check_id(&mut ctx, template);
        board.check_schema(&mut ctx);
        board.check_chip(&mut ctx);
        board.check_flash_fields(&mut ctx);
        board.check_usb(&mut ctx);
        board.check_link(&mut ctx);
        board.check_pins(&mut ctx);
        board.check_firmware_names(&mut ctx);
        board.load_partitions(&mut ctx, template, read);
        if ctx.errors.is_empty() {
            Ok(board)
        } else {
            Err(ctx.errors)
        }
    }

    /// Read `dir/board.toml` and the partition table next to it, then validate the board.
    ///
    /// Checks the rules that need only this folder. [`Registry::load`](crate::Registry::load)
    /// adds id uniqueness, the firmware crate features and the C firmware table mirror.
    ///
    /// # Errors
    ///
    /// Unreadable files and every violated rule.
    pub fn load(dir: &Path) -> Result<Board, Vec<BoardError>> {
        let folder = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let file = dir.join("board.toml");
        let text = std::fs::read_to_string(&file).map_err(|e| {
            vec![BoardError::new(
                &folder,
                Rule::Files,
                format!("cannot read {}: {e}", file.display()),
            )]
        })?;
        Board::parse(&folder, &text, &|name| {
            std::fs::read_to_string(dir.join(name)).ok()
        })
    }

    fn check_id(&self, ctx: &mut Ctx<'_>, template: bool) {
        if template {
            if self.id != TEMPLATE_ID {
                ctx.fail(
                    Rule::Id,
                    format!(
                        "id {:?} must be {TEMPLATE_ID:?} in the template folder",
                        self.id
                    ),
                );
            }
            return;
        }
        if self.id.starts_with('_') {
            ctx.fail(
                Rule::Id,
                format!(
                    "id {:?} starts with '_', which is reserved for boards/{TEMPLATE_ID}",
                    self.id
                ),
            );
        } else if !id_is_valid(&self.id) {
            ctx.fail(
                Rule::Id,
                format!(
                    "id {:?} must be 3 to 32 characters of a-z, 0-9 and '-'",
                    self.id
                ),
            );
        }
        if self.id != ctx.folder {
            ctx.fail(
                Rule::Id,
                format!(
                    "id {:?} does not match its folder boards/{}: rename one of them",
                    self.id, ctx.folder
                ),
            );
        }
    }

    fn check_schema(&self, ctx: &mut Ctx<'_>) {
        if self.schema != SCHEMA_VERSION {
            ctx.fail(
                Rule::Schema,
                format!(
                    "schema must be {SCHEMA_VERSION}, got {} (this checker reads schema {SCHEMA_VERSION} only)",
                    self.schema
                ),
            );
        }
        if self.name.trim().is_empty() {
            ctx.fail(Rule::Schema, "name must not be empty");
        }
    }

    fn check_chip(&self, ctx: &mut Ctx<'_>) {
        let family = &self.chip.family;
        match chips::lookup(family) {
            None => ctx.fail(
                Rule::Chip,
                format!("chip.family: {}", chips::unknown_family_message(family)),
            ),
            Some(info) => {
                if family != info.name {
                    ctx.fail(
                        Rule::Chip,
                        format!(
                            "chip.family {family:?} must be written as the espflash name {:?}",
                            info.name
                        ),
                    );
                }
                if let Some(msg) = info.rejection() {
                    ctx.fail(Rule::Chip, format!("chip.family {family:?}: {msg}"));
                }
                if let Some(cores) = info.supported_cores {
                    if self.chip.cores != cores {
                        let why = if self.chip.cores == 1 {
                            chips::SINGLE_CORE_MESSAGE.to_owned()
                        } else {
                            format!("the firmware needs a chip with {cores} cores")
                        };
                        ctx.fail(
                            Rule::Chip,
                            format!("chip.cores must be {cores}, got {}: {why}", self.chip.cores),
                        );
                    }
                }
            }
        }
        if !self.chip.bt_classic {
            ctx.fail(
                Rule::Chip,
                "chip.bt_classic must be true: a Switch Pro Controller needs Bluetooth Classic (BR/EDR), \
                 and a board without it cannot work",
            );
        }
        if parse_revision(&self.chip.min_revision).is_none() {
            ctx.fail(
                Rule::Chip,
                format!(
                    "chip.min_revision {:?} must look like \"1.0\" (major.minor)",
                    self.chip.min_revision
                ),
            );
        }
    }

    fn check_flash_fields(&self, ctx: &mut Ctx<'_>) {
        let flash = &self.flash;
        if !KNOWN_FLASH_METHODS.contains(&flash.method.as_str()) {
            ctx.fail(
                Rule::Flash,
                format!(
                    "flash.method {:?} is not implemented by the app (known: {})",
                    flash.method,
                    KNOWN_FLASH_METHODS.join(", ")
                ),
            );
        }
        if !(115_200..=2_000_000).contains(&flash.baud) {
            ctx.fail(
                Rule::Flash,
                format!(
                    "flash.baud {} must be between 115200 and 2000000",
                    flash.baud
                ),
            );
        }
        if let Some(info) = chips::lookup(&self.chip.family) {
            if info.supported_cores.is_some() && flash.bootloader_offset != info.bootloader_offset {
                ctx.fail(
                    Rule::Flash,
                    format!(
                        "flash.bootloader_offset {:#x} is wrong for {}: its ROM loads the bootloader from {:#x}",
                        flash.bootloader_offset, info.display, info.bootloader_offset
                    ),
                );
            }
        }
        if !flash.partition_table_offset.is_multiple_of(SECTOR) {
            ctx.fail(
                Rule::Flash,
                format!(
                    "flash.partition_table_offset {:#x} must be a multiple of {SECTOR:#x}",
                    flash.partition_table_offset
                ),
            );
        }
        if flash.partition_table_offset <= flash.bootloader_offset {
            ctx.fail(
                Rule::Flash,
                format!(
                    "flash.partition_table_offset {:#x} must be after the bootloader at {:#x}",
                    flash.partition_table_offset, flash.bootloader_offset
                ),
            );
        }
        let file = flash.partitions.as_str();
        if file.is_empty() || file.contains(['/', '\\']) || file == ".." || file == "." {
            ctx.fail(
                Rule::Flash,
                format!(
                    "flash.partitions {file:?} must be a file name inside the board folder (no path)"
                ),
            );
        }
    }

    fn check_usb(&self, ctx: &mut Ctx<'_>) {
        let mut seen: Vec<(u16, u16)> = Vec::new();
        for (i, bridge) in self.usb.bridges.iter().enumerate() {
            if bridge.vid == 0 || bridge.pid == 0 {
                ctx.fail(
                    Rule::Usb,
                    format!(
                        "usb.bridges[{i}] ({}) has vid {:#06x} and pid {:#06x}: both must be non-zero",
                        bridge.name, bridge.vid, bridge.pid
                    ),
                );
            }
            if seen.contains(&(bridge.vid, bridge.pid)) {
                ctx.fail(
                    Rule::Usb,
                    format!(
                        "usb.bridges[{i}] repeats {:04X}:{:04X}: list each VID:PID once",
                        bridge.vid, bridge.pid
                    ),
                );
            }
            seen.push((bridge.vid, bridge.pid));
            if bridge.name.trim().is_empty() {
                ctx.fail(
                    Rule::Usb,
                    format!("usb.bridges[{i}].name must not be empty"),
                );
            }
        }
    }

    fn check_link(&self, ctx: &mut Ctx<'_>) {
        let link = &self.link;
        if link.uart > 2 {
            ctx.fail(
                Rule::Link,
                format!("link.uart {} must be 0, 1 or 2", link.uart),
            );
        }
        if !(9_600..=5_000_000).contains(&link.baud) {
            ctx.fail(
                Rule::Link,
                format!("link.baud {} must be between 9600 and 5000000", link.baud),
            );
        }
        if link.tx_pin == link.rx_pin {
            ctx.fail(
                Rule::Link,
                format!(
                    "link.tx_pin and link.rx_pin are both GPIO {}: they must differ",
                    link.tx_pin
                ),
            );
        }
        let Some(map) = chips::lookup(&self.chip.family).and_then(|c| c.gpio) else {
            return;
        };
        if let Some(problem) = gpio_problem(&map, link.tx_pin, true) {
            ctx.fail(Rule::Link, format!("link.tx_pin {} {problem}", link.tx_pin));
        }
        if let Some(problem) = gpio_problem(&map, link.rx_pin, false) {
            ctx.fail(Rule::Link, format!("link.rx_pin {} {problem}", link.rx_pin));
        }
    }

    fn check_pins(&self, ctx: &mut Ctx<'_>) {
        let map = chips::lookup(&self.chip.family).and_then(|c| c.gpio);
        if let Some(led) = self.pins.status_led {
            if let Some(map) = &map {
                if let Some(problem) = gpio_problem(map, led.gpio, true) {
                    ctx.fail(
                        Rule::Pins,
                        format!("pins.status_led.gpio {} {problem}", led.gpio),
                    );
                }
            }
            if led.gpio == self.link.tx_pin || led.gpio == self.link.rx_pin {
                ctx.fail(
                    Rule::Pins,
                    format!(
                        "pins.status_led.gpio {} is a link pin (tx {}, rx {})",
                        led.gpio, self.link.tx_pin, self.link.rx_pin
                    ),
                );
            }
        }
        if let (Some(button), Some(map)) = (self.pins.boot_button, &map) {
            if let Some(problem) = gpio_problem(map, button, false) {
                ctx.fail(Rule::Pins, format!("pins.boot_button {button} {problem}"));
            }
        }
    }

    fn check_firmware_names(&self, ctx: &mut Ctx<'_>) {
        if !KNOWN_FIRMWARE_CRATES.contains(&self.firmware.crate_name.as_str()) {
            ctx.fail(
                Rule::Firmware,
                format!(
                    "firmware.crate {:?} is unknown (known: {})",
                    self.firmware.crate_name,
                    KNOWN_FIRMWARE_CRATES.join(", ")
                ),
            );
        }
        let mut seen: Vec<&str> = Vec::new();
        for feature in &self.firmware.features {
            if seen.contains(&feature.as_str()) {
                ctx.fail(
                    Rule::Firmware,
                    format!("firmware.features lists {feature:?} twice"),
                );
            }
            seen.push(feature);
        }
    }

    /// Rules 4 (size) and 5 on the partition table; fills `self.partitions`.
    fn load_partitions(
        &mut self,
        ctx: &mut Ctx<'_>,
        template: bool,
        read: &dyn Fn(&str) -> Option<String>,
    ) {
        let name = self.flash.partitions.clone();
        let Some(text) = read(&name) else {
            if !template {
                ctx.fail(
                    Rule::Partitions,
                    format!(
                        "flash.partitions {name:?} was not found in boards/{}: copy esp32-devkit's partitions.csv",
                        ctx.folder
                    ),
                );
            }
            return;
        };
        match partitions::parse(&text) {
            Ok(parts) => {
                self.check_partitions(ctx, &parts);
                self.partitions = parts;
            }
            Err(msg) => ctx.fail(Rule::Partitions, msg),
        }
    }

    fn check_partitions(&self, ctx: &mut Ctx<'_>, parts: &[Partition]) {
        let flash = &self.flash;
        let table = Region::new(flash.partition_table_offset, PARTITION_TABLE_SIZE);
        let bootloader = Region {
            start: flash.bootloader_offset,
            end: flash.partition_table_offset.max(flash.bootloader_offset),
        };
        for p in parts {
            if !p.offset.is_multiple_of(SECTOR) {
                ctx.fail(
                    Rule::Partitions,
                    format!(
                        "partition {:?} starts at {:#x}, which is not a multiple of {SECTOR:#x}",
                        p.name, p.offset
                    ),
                );
            }
            if u64::from(p.offset) + u64::from(p.size) > u64::from(u32::MAX) {
                ctx.fail(
                    Rule::Partitions,
                    format!("partition {:?} runs past 4 GB", p.name),
                );
                return;
            }
            if p.region().overlaps(bootloader) {
                ctx.fail(
                    Rule::Partitions,
                    format!(
                        "partition {:?} ({:#x}..{:#x}) overlaps the bootloader ({:#x}..{:#x})",
                        p.name,
                        p.region().start,
                        p.region().end,
                        bootloader.start,
                        bootloader.end
                    ),
                );
            }
            if p.region().overlaps(table) {
                ctx.fail(
                    Rule::Partitions,
                    format!(
                        "partition {:?} ({:#x}..{:#x}) overlaps the partition table ({:#x}..{:#x})",
                        p.name,
                        p.region().start,
                        p.region().end,
                        table.start,
                        table.end
                    ),
                );
            }
        }
        for (i, a) in parts.iter().enumerate() {
            for b in &parts[i + 1..] {
                if a.region().overlaps(b.region()) {
                    ctx.fail(
                        Rule::Partitions,
                        format!(
                            "partition {:?} ({:#x}..{:#x}) overlaps {:?} ({:#x}..{:#x})",
                            a.name,
                            a.region().start,
                            a.region().end,
                            b.name,
                            b.region().start,
                            b.region().end
                        ),
                    );
                }
            }
        }
        match parts.iter().find(|p| p.name == flash.app_partition) {
            None => ctx.fail(
                Rule::Partitions,
                format!(
                    "flash.app_partition {:?} is not in {} (partitions: {})",
                    flash.app_partition,
                    flash.partitions,
                    names(parts)
                ),
            ),
            Some(app) => {
                if app.kind != "app" {
                    ctx.fail(
                        Rule::Partitions,
                        format!(
                            "flash.app_partition {:?} is a {} partition: it must be of type app",
                            app.name, app.kind
                        ),
                    );
                }
                if !app.offset.is_multiple_of(APP_ALIGN) {
                    ctx.fail(
                        Rule::Partitions,
                        format!(
                            "app partition {:?} starts at {:#x}: ESP-IDF needs {APP_ALIGN:#x} alignment for apps",
                            app.name, app.offset
                        ),
                    );
                }
            }
        }
        for name in &flash.protect {
            if !parts.iter().any(|p| &p.name == name) {
                ctx.fail(
                    Rule::Partitions,
                    format!(
                        "flash.protect names {name:?}, which is not in {} (partitions: {})",
                        flash.partitions,
                        names(parts)
                    ),
                );
            }
            if *name == flash.app_partition {
                ctx.fail(
                    Rule::Partitions,
                    format!(
                        "flash.protect lists the app partition {name:?}, which every flash writes"
                    ),
                );
            }
        }
        match parts.iter().find(|p| p.is_nvs()) {
            None => ctx.fail(
                Rule::Partitions,
                "the partition table has no nvs partition (type data, subtype nvs): \
                 pairing keys and settings live there",
            ),
            Some(nvs) => {
                if !flash.protect.contains(&nvs.name) {
                    ctx.fail(
                        Rule::Partitions,
                        format!(
                            "flash.protect must list {:?}: a normal flash must never write the pairing",
                            nvs.name
                        ),
                    );
                }
            }
        }
        if let Some(last) = parts.iter().max_by_key(|p| p.region().end) {
            let end = u64::from(last.offset) + u64::from(last.size);
            if end > u64::from(flash.min_size.bytes()) {
                ctx.fail(
                    Rule::Flash,
                    format!(
                        "flash.min_size {} is smaller than the end of the last partition ({:?} ends at {end:#x}, {} needed)",
                        flash.min_size,
                        last.name,
                        smallest_size_for(end)
                    ),
                );
            }
        }
    }

    /// The app partition of the table, when the table was read.
    pub fn app_partition(&self) -> Option<&Partition> {
        self.partitions
            .iter()
            .find(|p| p.name == self.flash.app_partition)
    }

    /// Flash ranges a normal flash must never write (`flash.protect`), in table order.
    pub fn protected_regions(&self) -> Vec<(String, Region)> {
        self.partitions
            .iter()
            .filter(|p| self.flash.protect.contains(&p.name))
            .map(|p| (p.name.clone(), p.region()))
            .collect()
    }

    /// Range of the second-stage bootloader image.
    pub fn bootloader_region(&self) -> Region {
        Region {
            start: self.flash.bootloader_offset,
            end: self.flash.partition_table_offset,
        }
    }

    /// Range reserved for the partition table image.
    pub fn partition_table_region(&self) -> Region {
        Region::new(self.flash.partition_table_offset, PARTITION_TABLE_SIZE)
    }

    /// True when the app builds and offers this board (`status` is not `planned`).
    pub fn is_offered(&self) -> bool {
        self.status != crate::Status::Planned
    }
}

fn names(parts: &[Partition]) -> String {
    parts
        .iter()
        .map(|p| p.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn smallest_size_for(end: u64) -> String {
    [1u64, 2, 4, 8, 16, 32, 64, 128]
        .iter()
        .find(|mb| **mb << 20 >= end)
        .map_or_else(|| "a larger flash".to_owned(), |mb| format!("{mb}MB"))
}

fn parse_revision(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}
