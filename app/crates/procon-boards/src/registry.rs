//! The set of boards: loading `boards/`, the embedded copy for the app, matching a detected chip,
//! the CI matrix, and the rules that need the whole repository (uniqueness, firmware features,
//! the C firmware table mirror).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Serialize;

use crate::chips::{self, DeviceFacts};
use crate::error::{BoardError, BoardErrors, Rule};
use crate::schema::{Board, Status};
use crate::validate::TEMPLATE_ID;

pub(crate) struct EmbeddedBoard {
    folder: &'static str,
    toml: &'static str,
    files: &'static [(&'static str, &'static str)],
}

include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

/// Where the rules that look outside `boards/` find their files.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `Cargo.toml` of the platform crate `procon-firmware` (rule 8). `None`: the features of
    /// every board must be empty.
    pub firmware_manifest: Option<PathBuf>,
    /// `partitions.csv` of the C firmware (rule 10). `None`: the C firmware is gone, no mirror.
    pub c_partitions: Option<PathBuf>,
}

impl Env {
    /// Look next to the boards folder: `../firmware-rs/Cargo.toml` (or `../firmware/Cargo.toml` once
    /// the Rust firmware took that folder) and `../firmware/partitions.csv`.
    pub fn discover(boards_root: &Path) -> Env {
        let repo = boards_root.join("..");
        let firmware_manifest = ["firmware-rs", "firmware"]
            .iter()
            .map(|d| repo.join(d).join("Cargo.toml"))
            .find(|p| package_name(p).as_deref() == Some("procon-firmware"));
        let c_partitions =
            Some(repo.join("firmware").join("partitions.csv")).filter(|p| p.is_file());
        Env {
            firmware_manifest,
            c_partitions,
        }
    }
}

fn package_name(manifest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let table: toml::Table = text.parse().ok()?;
    table
        .get("package")?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

fn crate_features(manifest: &Path) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(manifest)
        .map_err(|e| format!("cannot read {}: {e}", manifest.display()))?;
    let table: toml::Table = text
        .parse()
        .map_err(|e| format!("{} is not valid TOML: {e}", manifest.display()))?;
    Ok(table
        .get("features")
        .and_then(|f| f.as_table())
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default())
}

/// One entry of the CI build matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatrixEntry {
    /// Board id (`PROCON_BOARD`).
    pub board: String,
    /// Cargo features, comma separated.
    pub features: String,
}

/// The CI build matrix as GitHub Actions reads it: `{"include":[...]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Matrix {
    /// One entry per board that CI builds.
    pub include: Vec<MatrixEntry>,
}

impl Matrix {
    /// Compact JSON, for `fromJSON` in a workflow.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| String::from("{\"include\":[]}"))
    }
}

/// A USB-UART bridge and the boards that list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbCandidate {
    /// Vendor id.
    pub vid: u16,
    /// Product id.
    pub pid: u16,
    /// Chip name of the first board that lists it.
    pub name: String,
    /// Ids of the boards that list it.
    pub boards: Vec<String>,
}

/// A board that fits a detected chip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Candidate {
    /// Board id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Board status (`supported` boards come first).
    pub status: Status,
}

/// Why a detected chip gets no board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RejectionKind {
    /// Not an ESP32 with Bluetooth Classic (S2, S3, C-series, H2, P4, unknown).
    UnsupportedChip,
    /// A single-core ESP32 (ESP32-SOLO).
    SingleCore,
    /// An ESP32 whose eFuses disable Bluetooth.
    NoBluetooth,
    /// A supported chip, but no board file describes it.
    NoMatchingBoard,
}

/// A refusal with the sentence to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejection {
    /// What kind of refusal.
    pub kind: RejectionKind,
    /// The sentence for the user.
    pub message: String,
}

/// Result of matching a detected chip against the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Boards that fit, supported ones first, then by id. The app picks when there is one.
    Boards(Vec<Candidate>),
    /// The chip cannot run the bridge, or no board file fits it.
    Rejected(Rejection),
}

/// Every board of `boards/`, plus the template.
#[derive(Debug, Clone)]
pub struct Registry {
    boards: Vec<Board>,
    template: Option<Board>,
}

impl Registry {
    /// Load and validate `boards/` with every rule of the design, looking for the firmware crate
    /// and the C firmware next to it ([`Env::discover`]).
    ///
    /// # Errors
    ///
    /// All problems found, across all boards.
    pub fn load(boards_root: &Path) -> Result<Registry, BoardErrors> {
        Registry::load_with(boards_root, &Env::discover(boards_root))
    }

    /// [`Registry::load`] with explicit places for rules 8 and 10.
    ///
    /// # Errors
    ///
    /// All problems found, across all boards.
    pub fn load_with(boards_root: &Path, env: &Env) -> Result<Registry, BoardErrors> {
        let mut errors = Vec::new();
        let entries = match std::fs::read_dir(boards_root) {
            Ok(rd) => rd,
            Err(e) => {
                return Err(BoardErrors(vec![BoardError::new(
                    "boards",
                    Rule::Files,
                    format!("cannot read {}: {e}", boards_root.display()),
                )]))
            }
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        let mut parsed: Vec<(String, Board)> = Vec::new();
        for dir in &dirs {
            let folder = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            match Board::load(dir) {
                Ok(board) => parsed.push((folder, board)),
                Err(mut errs) => errors.append(&mut errs),
            }
        }
        let features = env
            .firmware_manifest
            .as_deref()
            .map(|m| crate_features(m).map_err(|e| (m.to_owned(), e)));
        let csv_mirror = env.c_partitions.as_deref().map(|p| {
            std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
        });
        for (folder, board) in &parsed {
            check_firmware_features(folder, board, features.as_ref(), &mut errors);
            if board.id == "esp32-devkit" {
                check_csv_mirror(folder, board, boards_root, csv_mirror.as_ref(), &mut errors);
            }
        }
        let mut registry = Registry::from_parsed(parsed, &mut errors);
        if registry.template.is_none() && errors.is_empty() {
            errors.push(BoardError::new(
                TEMPLATE_ID,
                Rule::Files,
                format!("boards/{TEMPLATE_ID}/board.toml is missing: the template must stay in the repository"),
            ));
        }
        if errors.is_empty() {
            registry.boards.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(registry)
        } else {
            Err(BoardErrors(errors))
        }
    }

    /// Ids are unique because each equals its folder name (rule 1, checked per board) and folder
    /// names are unique in a directory. The check below is for registries built from other
    /// sources than one folder tree.
    pub(crate) fn from_parsed(
        parsed: Vec<(String, Board)>,
        errors: &mut Vec<BoardError>,
    ) -> Registry {
        let mut boards: Vec<Board> = Vec::new();
        let mut template = None;
        for (folder, board) in parsed {
            if folder == TEMPLATE_ID {
                template = Some(board);
            } else if boards.iter().any(|b| b.id == board.id) {
                errors.push(BoardError::new(
                    &folder,
                    Rule::Id,
                    format!("id {:?} is used twice: ids must be unique", board.id),
                ));
            } else {
                boards.push(board);
            }
        }
        Registry { boards, template }
    }

    /// The registry compiled into the binary: every `boards/<id>/` of the repository at build time
    /// (not the template). CI proves it valid, so an invalid one is a bug of the build.
    ///
    /// # Panics
    ///
    /// When an embedded board is invalid. The test `embedded_registry_is_valid` and the `boards` CI
    /// job make this impossible on `main`.
    pub fn embedded() -> &'static Registry {
        static CELL: OnceLock<Registry> = OnceLock::new();
        CELL.get_or_init(|| {
            let mut errors = Vec::new();
            let mut parsed = Vec::new();
            for e in EMBEDDED {
                let read = |name: &str| {
                    e.files
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, text)| (*text).to_owned())
                };
                match Board::parse(e.folder, e.toml, &read) {
                    Ok(board) => parsed.push((e.folder.to_owned(), board)),
                    Err(mut errs) => errors.append(&mut errs),
                }
            }
            let mut registry = Registry::from_parsed(parsed, &mut errors);
            assert!(
                errors.is_empty(),
                "embedded boards are invalid: {}",
                BoardErrors(errors)
            );
            registry.boards.sort_by(|a, b| a.id.cmp(&b.id));
            registry
        })
    }

    /// Every board, by id. Includes `planned` boards.
    pub fn boards(&self) -> &[Board] {
        &self.boards
    }

    /// Boards the app offers and CI may build (`status` is not `planned`).
    pub fn offered(&self) -> impl Iterator<Item = &Board> {
        self.boards.iter().filter(|b| b.is_offered())
    }

    /// The commented template, when this registry was loaded from disk.
    pub fn template(&self) -> Option<&Board> {
        self.template.as_ref()
    }

    /// A board by id.
    pub fn get(&self, id: &str) -> Option<&Board> {
        self.boards.iter().find(|b| b.id == id)
    }

    /// Every USB bridge of the offered boards, once per VID:PID (for the port candidate list).
    pub fn usb_bridges(&self) -> Vec<UsbCandidate> {
        let mut out: Vec<UsbCandidate> = Vec::new();
        for board in self.offered() {
            for bridge in &board.usb.bridges {
                match out
                    .iter_mut()
                    .find(|c| c.vid == bridge.vid && c.pid == bridge.pid)
                {
                    Some(c) => c.boards.push(board.id.clone()),
                    None => out.push(UsbCandidate {
                        vid: bridge.vid,
                        pid: bridge.pid,
                        name: bridge.name.clone(),
                        boards: vec![board.id.clone()],
                    }),
                }
            }
        }
        out
    }

    /// Offered boards that list this USB VID:PID.
    pub fn boards_for_usb(&self, vid: u16, pid: u16) -> Vec<&Board> {
        self.offered()
            .filter(|b| b.usb.bridges.iter().any(|u| u.vid == vid && u.pid == pid))
            .collect()
    }

    /// The CI matrix: boards with `firmware.build = true` whose status is not `planned`.
    pub fn matrix(&self) -> Matrix {
        Matrix {
            include: self
                .offered()
                .filter(|b| b.firmware.build)
                .map(|b| MatrixEntry {
                    board: b.id.clone(),
                    features: b.firmware.features.join(","),
                })
                .collect(),
        }
    }

    /// Boards that fit a detected chip: same family, same core count, flash large enough,
    /// Bluetooth present. Supported boards first, then by id. Empty when the chip is refused
    /// (see [`Registry::classify`] for the reason).
    pub fn match_detected(&self, facts: &DeviceFacts) -> Vec<Candidate> {
        match self.classify(facts) {
            Verdict::Boards(c) => c,
            Verdict::Rejected(_) => Vec::new(),
        }
    }

    /// Decide what a detected chip means: candidate boards or the sentence that explains why not.
    pub fn classify(&self, facts: &DeviceFacts) -> Verdict {
        if let Some(message) = chips::chip_rejection(facts) {
            let kind = match message.as_str() {
                chips::SINGLE_CORE_MESSAGE => RejectionKind::SingleCore,
                chips::NO_BT_MESSAGE => RejectionKind::NoBluetooth,
                _ => RejectionKind::UnsupportedChip,
            };
            return Verdict::Rejected(Rejection { kind, message });
        }
        let family = chips::lookup(&facts.chip).map_or(facts.chip.as_str(), |c| c.name);
        let mut fits: Vec<&Board> = self
            .offered()
            .filter(|b| b.chip.family == family)
            .filter(|b| facts.cores().is_none_or(|c| c == b.chip.cores))
            .filter(|b| {
                facts
                    .flash_size
                    .is_none_or(|s| s >= b.flash.min_size.bytes())
            })
            .collect();
        if fits.is_empty() {
            return Verdict::Rejected(Rejection {
                kind: RejectionKind::NoMatchingBoard,
                message: no_match_message(facts),
            });
        }
        fits.sort_by_key(|b| (b.status != Status::Supported, b.id.clone()));
        Verdict::Boards(
            fits.into_iter()
                .map(|b| Candidate {
                    id: b.id.clone(),
                    name: b.name.clone(),
                    status: b.status,
                })
                .collect(),
        )
    }
}

fn no_match_message(facts: &DeviceFacts) -> String {
    let name = chips::lookup(&facts.chip).map_or("chip", |c| c.display);
    let mut details = Vec::new();
    if let Some(cores) = facts.cores() {
        details.push(format!("{cores} core{}", if cores == 1 { "" } else { "s" }));
    }
    if let Some(size) = facts.flash_size {
        details.push(format!(
            "{} flash",
            crate::FlashSize::from_bytes(size)
                .map_or_else(|| format!("{size} bytes"), |s| s.to_string())
        ));
    }
    if details.is_empty() {
        format!("No board file matches this {name}.")
    } else {
        format!(
            "No board file matches this {name} ({}).",
            details.join(", ")
        )
    }
}

impl Board {
    /// Check a connected chip against this board before writing anything (flash job step 4).
    /// Returns the sentence to show when the chip cannot take this board's image.
    ///
    /// # Errors
    ///
    /// The refusal text: an unsupported chip, another family, another core count, a flash that
    /// is too small, or Bluetooth disabled.
    pub fn check_device(&self, facts: &DeviceFacts) -> Result<(), String> {
        if let Some(message) = chips::chip_rejection(facts) {
            return Err(message);
        }
        let family = chips::lookup(&facts.chip).map_or(facts.chip.as_str(), |c| c.name);
        if family != self.chip.family {
            return Err(format!(
                "Board {:?} is for {}, but the connected chip is {}.",
                self.id,
                chips::lookup(&self.chip.family).map_or(self.chip.family.as_str(), |c| c.display),
                chips::lookup(&facts.chip).map_or(facts.chip.as_str(), |c| c.display),
            ));
        }
        if let Some(cores) = facts.cores() {
            if cores != self.chip.cores {
                return Err(format!(
                    "Board {:?} needs a chip with {} core(s), the connected chip has {cores}.",
                    self.id, self.chip.cores
                ));
            }
        }
        if let Some(size) = facts.flash_size {
            if size < self.flash.min_size.bytes() {
                return Err(format!(
                    "The flash of the connected chip is {}, board {:?} needs at least {}.",
                    crate::FlashSize::from_bytes(size)
                        .map_or_else(|| format!("{size} bytes"), |s| s.to_string()),
                    self.id,
                    self.flash.min_size
                ));
            }
        }
        Ok(())
    }
}

/// Rule 8: features exist in the platform crate.
fn check_firmware_features(
    folder: &str,
    board: &Board,
    features: Option<&Result<Vec<String>, (PathBuf, String)>>,
    errors: &mut Vec<BoardError>,
) {
    if board.firmware.features.is_empty() {
        return;
    }
    match features {
        None => errors.push(BoardError::new(
            folder,
            Rule::Firmware,
            format!(
                "firmware.features {:?} cannot be checked: no firmware-rs/Cargo.toml (package {:?}) next to boards/",
                board.firmware.features, board.firmware.crate_name
            ),
        )),
        Some(Err((_, msg))) => errors.push(BoardError::new(folder, Rule::Firmware, msg.clone())),
        Some(Ok(known)) => {
            for feature in &board.firmware.features {
                if !known.contains(feature) {
                    errors.push(BoardError::new(
                        folder,
                        Rule::Firmware,
                        format!(
                            "firmware.features: {feature:?} is not a feature of {} (features: {})",
                            board.firmware.crate_name,
                            known.join(", ")
                        ),
                    ));
                }
            }
        }
    }
}

/// Rule 10: the board's table is the C firmware's table.
fn check_csv_mirror(
    folder: &str,
    board: &Board,
    boards_root: &Path,
    c_csv: Option<&Result<String, String>>,
    errors: &mut Vec<BoardError>,
) {
    let Some(c_csv) = c_csv else { return };
    let c_csv = match c_csv {
        Ok(text) => text,
        Err(msg) => {
            errors.push(BoardError::new(folder, Rule::CsvMirror, msg.clone()));
            return;
        }
    };
    let path = boards_root.join(folder).join(&board.flash.partitions);
    let Ok(own) = std::fs::read_to_string(&path) else {
        return; // already reported by Board::load
    };
    if own.replace("\r\n", "\n") != c_csv.replace("\r\n", "\n") {
        errors.push(BoardError::new(
            folder,
            Rule::CsvMirror,
            format!(
                "boards/{folder}/{} differs from firmware/partitions.csv: while the C firmware exists \
                 both must be the same file, or pairings are lost when switching firmware",
                board.flash.partitions
            ),
        ));
    }
}
