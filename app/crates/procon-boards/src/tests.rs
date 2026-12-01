//! One rejection test per rule of `docs/V2-DESIGN.md` 5.3 (each with its sentence), a test per
//! chip message, matching, the matrix, and cross-checks against the C firmware's table.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::chips::DeviceFacts;
use crate::registry::{Env, RejectionKind, Verdict};
use crate::{Board, BoardError, Registry, Rule, Status};

const BASE: &str = include_str!("../../../../boards/esp32-devkit/board.toml");
const CSV: &str = include_str!("../../../../boards/esp32-devkit/partitions.csv");
const TEMPLATE: &str = include_str!("../../../../boards/_template/board.toml");

/// `partitions.bin` of the shipped C build (staged manifest, `docs/V2-DESIGN.md` 3.5.6).
const C_PARTITIONS_BIN_SHA256: &str =
    "a11982a2601a607baadac94c0f21fdb7fdbf910249ed5ba58af40be62c2ee98a";

fn mutate(from: &str, to: &str) -> String {
    assert!(BASE.contains(from), "the base board has no {from:?}");
    BASE.replacen(from, to, 1)
}

fn parse_in(folder: &str, toml: &str, csv: &str) -> Result<Board, Vec<BoardError>> {
    Board::parse(folder, toml, &|name| {
        (name == "partitions.csv").then(|| csv.to_owned())
    })
}

fn parse(toml: &str) -> Result<Board, Vec<BoardError>> {
    parse_in("esp32-devkit", toml, CSV)
}

#[track_caller]
fn assert_rejected(result: Result<Board, Vec<BoardError>>, rule: Rule, sentence: &str) {
    let errors = result.expect_err("the board should be rejected");
    assert!(
        errors
            .iter()
            .any(|e| e.rule == rule && e.message.contains(sentence)),
        "expected a {rule:?} error containing {sentence:?}, got:\n{}",
        errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

struct TempTree(PathBuf);

impl TempTree {
    fn new(name: &str) -> TempTree {
        let dir = std::env::temp_dir().join(format!("procon-boards-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempTree(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// `boards/esp32-devkit` and `boards/_template` as in the repository.
    fn with_repo_boards(name: &str) -> TempTree {
        let tree = TempTree::new(name);
        tree.write("boards/esp32-devkit/board.toml", BASE);
        tree.write("boards/esp32-devkit/partitions.csv", CSV);
        tree.write("boards/_template/board.toml", TEMPLATE);
        tree
    }

    fn boards(&self) -> PathBuf {
        self.0.join("boards")
    }
}

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn load(tree: &TempTree, env: &Env) -> Result<Registry, Vec<BoardError>> {
    Registry::load_with(&tree.boards(), env).map_err(|e| e.0)
}

fn repo_boards() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../boards")
}

// --- the shipped files ---------------------------------------------------------------------------

#[test]
fn esp32_devkit_is_valid() {
    let board = parse(BASE).expect("esp32-devkit validates");
    assert_eq!(board.id, "esp32-devkit");
    assert_eq!(board.status, Status::Supported);
    assert_eq!(board.flash.min_size.to_string(), "4MB");
    assert_eq!(board.partitions.len(), 3);
    assert_eq!(board.app_partition().unwrap().offset, 0x10000);
    let protected: Vec<_> = board
        .protected_regions()
        .into_iter()
        .map(|(n, r)| (n, r.start, r.end))
        .collect();
    assert_eq!(
        protected,
        [
            ("nvs".to_owned(), 0x9000, 0xF000),
            ("phy_init".to_owned(), 0xF000, 0x1000 + 0xF000)
        ]
    );
    assert_eq!(board.bootloader_region().len(), 0x7000);
}

#[test]
fn template_is_valid_in_shape_and_planned() {
    let board = Board::parse("_template", TEMPLATE, &|_| None).expect("template validates");
    assert_eq!(board.id, "_template");
    assert_eq!(board.status, Status::Planned);
    assert!(!board.firmware.build);
    assert!(
        board.partitions.is_empty(),
        "the template has no partition table"
    );
}

#[test]
fn template_id_is_reserved() {
    let bad = TEMPLATE.replacen("id = \"_template\"", "id = \"mine\"", 1);
    assert_rejected(
        Board::parse("_template", &bad, &|_| None),
        Rule::Id,
        "must be \"_template\" in the template folder",
    );
    let copy = TEMPLATE.replace("planned", "supported");
    assert_rejected(
        parse_in("mine-board", &copy, CSV),
        Rule::Id,
        "starts with '_', which is reserved",
    );
}

#[test]
fn partitions_equal_firmware_csv() {
    let c_csv = include_str!("../../../../firmware/partitions.csv");
    assert_eq!(
        CSV.replace("\r\n", "\n"),
        c_csv.replace("\r\n", "\n"),
        "boards/esp32-devkit/partitions.csv must equal firmware/partitions.csv while the C firmware exists"
    );
}

#[test]
fn partitions_csv_builds_the_partitions_bin_of_the_c_firmware() {
    let table = esp_idf_part::PartitionTable::try_from_str(CSV).expect("IDF parser reads the CSV");
    let bin = table.to_bin().expect("binary table");
    let hash = Sha256::digest(&bin);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex, C_PARTITIONS_BIN_SHA256);
}

#[test]
fn our_csv_reader_agrees_with_the_idf_parser() {
    let ours = crate::partitions::parse(CSV).unwrap();
    let theirs = esp_idf_part::PartitionTable::try_from_str(CSV).unwrap();
    let theirs = theirs.partitions();
    assert_eq!(ours.len(), theirs.len());
    for (a, b) in ours.iter().zip(theirs) {
        assert_eq!(a.name, b.name());
        assert_eq!(a.offset, b.offset());
        assert_eq!(a.size, b.size());
    }
}

#[test]
fn registry_loads_the_repository() {
    let registry = Registry::load(&repo_boards()).unwrap_or_else(|e| panic!("{e}"));
    let ids: Vec<_> = registry.boards().iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, ["esp32-devkit"]);
    assert!(registry.template().is_some());
}

#[test]
fn embedded_registry_is_valid() {
    let registry = Registry::embedded();
    assert_eq!(registry.boards().len(), 1);
    assert_eq!(registry.get("esp32-devkit").unwrap().partitions.len(), 3);
    assert!(registry.get("_template").is_none());
}

#[test]
fn matrix_lists_the_boards_ci_builds() {
    let registry = Registry::embedded();
    assert_eq!(
        registry.matrix().to_json(),
        r#"{"include":[{"board":"esp32-devkit","features":""}]}"#
    );
}

// --- rule 1: id -----------------------------------------------------------------------------------

#[test]
fn rule1_id_must_match_the_folder() {
    assert_rejected(
        parse_in(
            "esp32-devkit",
            &mutate("id = \"esp32-devkit\"", "id = \"other-board\""),
            CSV,
        ),
        Rule::Id,
        "does not match its folder boards/esp32-devkit",
    );
}

#[test]
fn rule1_id_charset_and_length() {
    for bad in [
        "ESP32-Devkit",
        "esp32_devkit",
        "ab",
        &"x".repeat(33),
        "dev kit",
    ] {
        let toml = mutate("id = \"esp32-devkit\"", &format!("id = \"{bad}\""));
        assert_rejected(
            parse_in(bad, &toml, CSV),
            Rule::Id,
            "must be 3 to 32 characters of a-z, 0-9 and '-'",
        );
    }
}

#[test]
fn rule1_ids_are_unique() {
    let tree = TempTree::with_repo_boards("dup");
    // A second folder claiming the same id fails the id == folder rule, so ids stay unique.
    tree.write("boards/copy-of-it/board.toml", BASE);
    tree.write("boards/copy-of-it/partitions.csv", CSV);
    let errors = load(&tree, &Env::default()).unwrap_err();
    assert!(
        errors.iter().any(|e| e.rule == Rule::Id
            && e.board == "copy-of-it"
            && e.message
                .contains("does not match its folder boards/copy-of-it")),
        "{errors:?}"
    );
    // The registry itself also refuses a repeated id.
    let board = parse(BASE).unwrap();
    let mut errors = Vec::new();
    let _ = Registry::from_parsed(
        vec![("a".into(), board.clone()), ("b".into(), board)],
        &mut errors,
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(
        errors[0].message,
        "id \"esp32-devkit\" is used twice: ids must be unique"
    );
}

// --- rule 2: schema -------------------------------------------------------------------------------

#[test]
fn rule2_schema_must_be_1() {
    assert_rejected(
        parse(&mutate("schema = 1", "schema = 2")),
        Rule::Schema,
        "schema must be 1, got 2",
    );
}

#[test]
fn rule2_unknown_fields_are_rejected() {
    assert_rejected(
        parse(&mutate("[chip]", "[chip]\nflavour = \"vanilla\"")),
        Rule::Schema,
        "unknown field `flavour`",
    );
    assert_rejected(
        parse(&format!("{BASE}\n[extra]\nx = 1\n")),
        Rule::Schema,
        "unknown field `extra`",
    );
}

#[test]
fn rule2_required_fields_must_be_present() {
    assert_rejected(
        parse(&mutate("cores = 2                                 # the firmware pins tasks to core 1: a single-core ESP32 (SOLO) is not this board\n", "")),
        Rule::Schema,
        "missing field `cores`",
    );
    assert_rejected(parse("schema = 1\n"), Rule::Schema, "missing field");
}

#[test]
fn rule2_bad_enum_values_are_rejected() {
    assert_rejected(
        parse(&mutate("status = \"supported\"", "status = \"done\"")),
        Rule::Schema,
        "unknown variant `done`",
    );
    assert_rejected(
        parse(&mutate("min_size = \"4MB\"", "min_size = \"3MB\"")),
        Rule::Schema,
        "flash size \"3MB\" is not one of",
    );
}

// --- rule 3: chip ---------------------------------------------------------------------------------

#[test]
fn rule3_ble_only_and_radio_less_families_are_rejected_with_the_chip_message() {
    for (family, sentence) in [
        ("esp32s2", "ESP32-S2 has no Bluetooth. A Switch Pro Controller needs Bluetooth Classic: use a classic ESP32 board (ESP32-WROOM-32)."),
        ("esp32s3", "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic, which a Switch Pro Controller needs. Use a classic ESP32 board (ESP32-WROOM-32)."),
        ("esp32c2", "ESP32-C2 has Bluetooth LE only"),
        ("esp32c3", "ESP32-C3 has Bluetooth LE only"),
        ("esp32c5", "ESP32-C5 has Bluetooth LE only"),
        ("esp32c6", "ESP32-C6 has Bluetooth LE only"),
        ("esp32c61", "ESP32-C61 has Bluetooth LE only"),
        ("esp32h2", "ESP32-H2 has Bluetooth LE only"),
        ("esp32p4", "ESP32-P4 has no radio."),
    ] {
        assert_rejected(
            parse(&mutate("family = \"esp32\"", &format!("family = \"{family}\""))),
            Rule::Chip,
            sentence,
        );
    }
}

#[test]
fn rule3_unknown_family_and_pico() {
    assert_rejected(
        parse(&mutate("family = \"esp32\"", "family = \"esp8266\"")),
        Rule::Chip,
        "\"esp8266\" is not a known chip family",
    );
    assert_rejected(
        parse(&mutate("family = \"esp32\"", "family = \"rp2040\"")),
        Rule::Chip,
        "Pico W / Pico 2 W",
    );
}

#[test]
fn rule3_board_must_say_bt_classic_true() {
    assert_rejected(
        parse(&mutate("bt_classic = true", "bt_classic = false")),
        Rule::Chip,
        "chip.bt_classic must be true",
    );
}

#[test]
fn rule3_single_core_esp32_is_rejected() {
    assert_rejected(
        parse(&mutate("cores = 2 ", "cores = 1 ")),
        Rule::Chip,
        "This is a single-core ESP32 (ESP32-SOLO)",
    );
}

#[test]
fn rule3_family_is_written_as_the_espflash_name() {
    assert_rejected(
        parse(&mutate("family = \"esp32\"", "family = \"ESP32\"")),
        Rule::Chip,
        "must be written as the espflash name \"esp32\"",
    );
}

// --- rule 4: flash --------------------------------------------------------------------------------

#[test]
fn rule4_flash_method_must_be_known() {
    assert_rejected(
        parse(&mutate("method = \"espflash\"", "method = \"uf2\"")),
        Rule::Flash,
        "flash.method \"uf2\" is not implemented by the app (known: espflash)",
    );
}

#[test]
fn rule4_min_size_must_hold_the_partitions() {
    assert_rejected(
        parse(&mutate("min_size = \"4MB\"", "min_size = \"1MB\"")),
        Rule::Flash,
        "flash.min_size 1MB is smaller than the end of the last partition (\"factory\" ends at 0x190000, 2MB needed)",
    );
}

#[test]
fn rule4_bootloader_offset_follows_the_chip() {
    assert_rejected(
        parse(&mutate(
            "bootloader_offset = 0x1000",
            "bootloader_offset = 0x0",
        )),
        Rule::Flash,
        "flash.bootloader_offset 0x0 is wrong for ESP32: its ROM loads the bootloader from 0x1000",
    );
}

#[test]
fn rule4_partitions_is_a_file_name() {
    assert_rejected(
        parse(&mutate(
            "partitions = \"partitions.csv\"",
            "partitions = \"../partitions.csv\"",
        )),
        Rule::Flash,
        "must be a file name inside the board folder",
    );
}

// --- rule 5: partitions ---------------------------------------------------------------------------

#[test]
fn rule5_app_partition_must_exist() {
    assert_rejected(
        parse(&mutate("app_partition = \"factory\"", "app_partition = \"ota_0\"")),
        Rule::Partitions,
        "flash.app_partition \"ota_0\" is not in partitions.csv (partitions: nvs, phy_init, factory)",
    );
}

#[test]
fn rule5_protected_partitions_must_exist() {
    assert_rejected(
        parse(&mutate(
            "protect = [\"nvs\", \"phy_init\"]",
            "protect = [\"nvs\", \"coredump\"]",
        )),
        Rule::Partitions,
        "flash.protect names \"coredump\", which is not in partitions.csv",
    );
}

#[test]
fn rule5_nvs_must_exist_and_be_protected() {
    let no_nvs =
        "phy_init, data, phy, 0xf000, 0x1000,\nfactory, app, factory, 0x10000, 0x180000,\n";
    let toml = mutate(
        "protect = [\"nvs\", \"phy_init\"]",
        "protect = [\"phy_init\"]",
    );
    assert_rejected(
        parse_in("esp32-devkit", &toml, no_nvs),
        Rule::Partitions,
        "the partition table has no nvs partition",
    );
    assert_rejected(
        parse(&toml),
        Rule::Partitions,
        "flash.protect must list \"nvs\": a normal flash must never write the pairing",
    );
}

#[test]
fn rule5_partitions_must_not_overlap() {
    let csv = "nvs, data, nvs, 0x9000, 0x6000,\nphy_init, data, phy, 0xf000, 0x1000,\nfactory, app, factory, 0x10000, 0x180000,\nextra, data, spiffs, 0x100000, 0x10000,\n";
    assert_rejected(
        parse_in("esp32-devkit", BASE, csv),
        Rule::Partitions,
        "partition \"factory\" (0x10000..0x190000) overlaps \"extra\" (0x100000..0x110000)",
    );
}

#[test]
fn rule5_partitions_must_not_touch_the_bootloader_or_the_table() {
    let csv = "nvs, data, nvs, 0x8000, 0x6000,\nphy_init, data, phy, 0xf000, 0x1000,\nfactory, app, factory, 0x10000, 0x180000,\n";
    assert_rejected(
        parse_in("esp32-devkit", BASE, csv),
        Rule::Partitions,
        "partition \"nvs\" (0x8000..0xe000) overlaps the partition table (0x8000..0x9000)",
    );
    let csv = "nvs, data, nvs, 0x9000, 0x6000,\nphy_init, data, phy, 0xf000, 0x1000,\nfactory, app, factory, 0x10000, 0x180000,\nlow, data, spiffs, 0x2000, 0x1000,\n";
    assert_rejected(
        parse_in("esp32-devkit", BASE, csv),
        Rule::Partitions,
        "partition \"low\" (0x2000..0x3000) overlaps the bootloader (0x1000..0x8000)",
    );
}

#[test]
fn rule5_app_partition_must_be_an_app_and_aligned() {
    let csv = "nvs, data, nvs, 0x9000, 0x6000,\nphy_init, data, phy, 0xf000, 0x1000,\nfactory, data, spiffs, 0x10000, 0x180000,\n";
    assert_rejected(
        parse_in("esp32-devkit", BASE, csv),
        Rule::Partitions,
        "is a data partition: it must be of type app",
    );
    let csv = "nvs, data, nvs, 0x9000, 0x6000,\nphy_init, data, phy, 0xf000, 0x1000,\nfactory, app, factory, 0x11000, 0x100000,\n";
    assert_rejected(
        parse_in("esp32-devkit", BASE, csv),
        Rule::Partitions,
        "ESP-IDF needs 0x10000 alignment for apps",
    );
}

#[test]
fn rule5_missing_or_broken_csv() {
    assert_rejected(
        Board::parse("esp32-devkit", BASE, &|_| None),
        Rule::Partitions,
        "flash.partitions \"partitions.csv\" was not found in boards/esp32-devkit",
    );
    assert_rejected(
        parse_in("esp32-devkit", BASE, "nvs, data, nvs, 0x9000\n"),
        Rule::Partitions,
        "partitions.csv line 1: expected Name, Type, SubType, Offset, Size",
    );
}

// --- rule 6: usb ----------------------------------------------------------------------------------

#[test]
fn rule6_vid_and_pid_are_non_zero() {
    assert_rejected(
        parse(&mutate(
            "vid = 0x10C4, pid = 0xEA60",
            "vid = 0x0000, pid = 0xEA60",
        )),
        Rule::Usb,
        "both must be non-zero",
    );
}

#[test]
fn rule6_no_duplicate_bridge() {
    assert_rejected(
        parse(&mutate(
            "vid = 0x1A86, pid = 0x7523",
            "vid = 0x10C4, pid = 0xEA60",
        )),
        Rule::Usb,
        "usb.bridges[1] repeats 10C4:EA60: list each VID:PID once",
    );
}

// --- rule 7: link pins ----------------------------------------------------------------------------

#[test]
fn rule7_tx_cannot_be_input_only() {
    assert_rejected(
        parse(&mutate("tx_pin = 1", "tx_pin = 35")),
        Rule::Link,
        "link.tx_pin 35 is input-only (GPIO 34..39 cannot drive an output)",
    );
}

#[test]
fn rule7_pins_must_exist_and_not_be_flash_pins() {
    assert_rejected(
        parse(&mutate("rx_pin = 3", "rx_pin = 40")),
        Rule::Link,
        "link.rx_pin 40 is not a GPIO of this chip (valid: 0..39)",
    );
    assert_rejected(
        parse(&mutate("rx_pin = 3", "rx_pin = 7")),
        Rule::Link,
        "link.rx_pin 7 is wired to the SPI flash (GPIO 6..11)",
    );
    assert_rejected(
        parse(&mutate("rx_pin = 3", "rx_pin = 1")),
        Rule::Link,
        "link.tx_pin and link.rx_pin are both GPIO 1: they must differ",
    );
}

// --- rule 8: firmware -----------------------------------------------------------------------------

#[test]
fn rule8_firmware_crate_must_be_known() {
    assert_rejected(
        parse(&mutate(
            "crate = \"procon-firmware\"",
            "crate = \"firmware-rp\"",
        )),
        Rule::Firmware,
        "firmware.crate \"firmware-rp\" is unknown (known: procon-firmware)",
    );
}

#[test]
fn rule8_features_must_exist_in_the_crate() {
    let tree = TempTree::with_repo_boards("features");
    tree.write(
        "boards/esp32-devkit/board.toml",
        &mutate("features = []", "features = [\"debug-log\", \"turbo\"]"),
    );
    tree.write(
        "firmware-rs/Cargo.toml",
        "[package]\nname = \"procon-firmware\"\nversion = \"0.4.0\"\n\n[features]\ndefault = []\ndebug-log = []\n",
    );
    let env = Env {
        firmware_manifest: Some(tree.0.join("firmware-rs/Cargo.toml")),
        c_partitions: None,
    };
    let errors = load(&tree, &env).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].rule, Rule::Firmware);
    assert_eq!(
        errors[0].message,
        "firmware.features: \"turbo\" is not a feature of procon-firmware (features: debug-log, default)"
    );
}

#[test]
fn rule8_features_cannot_be_checked_without_the_crate() {
    let tree = TempTree::with_repo_boards("nofeat");
    tree.write(
        "boards/esp32-devkit/board.toml",
        &mutate("features = []", "features = [\"debug-log\"]"),
    );
    let errors = load(&tree, &Env::default()).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.rule == Rule::Firmware && e.message.contains("cannot be checked")),
        "{errors:?}"
    );
}

#[test]
fn rule8_empty_features_need_no_crate() {
    let tree = TempTree::with_repo_boards("emptyfeat");
    load(&tree, &Env::default()).unwrap_or_else(|e| panic!("{e:?}"));
}

#[test]
fn env_discover_finds_the_firmware_crate_by_package_name() {
    let tree = TempTree::with_repo_boards("discover");
    tree.write(
        "firmware/Cargo.toml",
        "[package]\nname = \"something-else\"\n",
    );
    assert_eq!(Env::discover(&tree.boards()).firmware_manifest, None);
    tree.write(
        "firmware-rs/Cargo.toml",
        "[package]\nname = \"procon-firmware\"\n",
    );
    assert!(Env::discover(&tree.boards())
        .firmware_manifest
        .is_some_and(|p| p.ends_with("firmware-rs/Cargo.toml")));
}

// --- rule 9: pins ---------------------------------------------------------------------------------

#[test]
fn rule9_status_led_is_not_a_flash_pin() {
    assert_rejected(
        parse(&mutate(
            "boot_button = 0",
            "boot_button = 0\nstatus_led = { gpio = 7, active_high = true }",
        )),
        Rule::Pins,
        "pins.status_led.gpio 7 is wired to the SPI flash (GPIO 6..11) and cannot be used",
    );
}

#[test]
fn rule9_status_led_is_an_output_and_not_a_link_pin() {
    assert_rejected(
        parse(&mutate(
            "boot_button = 0",
            "boot_button = 0\nstatus_led = { gpio = 35, active_high = true }",
        )),
        Rule::Pins,
        "pins.status_led.gpio 35 is input-only",
    );
    assert_rejected(
        parse(&mutate(
            "boot_button = 0",
            "boot_button = 0\nstatus_led = { gpio = 1, active_high = false }",
        )),
        Rule::Pins,
        "pins.status_led.gpio 1 is a link pin (tx 1, rx 3)",
    );
}

#[test]
fn rule9_a_valid_status_led_passes() {
    let board = parse(&mutate(
        "boot_button = 0",
        "boot_button = 0\nstatus_led = { gpio = 2, active_high = true }",
    ))
    .unwrap();
    assert_eq!(board.pins.status_led.unwrap().gpio, 2);
}

// --- rule 10: the C firmware's table --------------------------------------------------------------

#[test]
fn rule10_board_table_must_equal_the_c_firmware_table() {
    let tree = TempTree::with_repo_boards("mirror");
    tree.write("firmware/partitions.csv", CSV);
    let env = Env {
        firmware_manifest: None,
        c_partitions: Some(tree.0.join("firmware/partitions.csv")),
    };
    load(&tree, &env).unwrap_or_else(|e| panic!("{e:?}"));

    tree.write(
        "firmware/partitions.csv",
        &CSV.replace("0x180000", "0x1c0000"),
    );
    let errors = load(&tree, &env).unwrap_err();
    assert!(
        errors.iter().any(|e| e.rule == Rule::CsvMirror
            && e.message.contains(
                "boards/esp32-devkit/partitions.csv differs from firmware/partitions.csv"
            )),
        "{errors:?}"
    );
}

#[test]
fn rule10_does_not_apply_once_the_c_firmware_is_gone() {
    let tree = TempTree::with_repo_boards("nomirror");
    tree.write(
        "boards/esp32-devkit/partitions.csv",
        &CSV.replace("0x180000", "0x100000"),
    );
    load(&tree, &Env::default()).unwrap_or_else(|e| panic!("{e:?}"));
}

// --- tree-level -----------------------------------------------------------------------------------

#[test]
fn the_template_is_required() {
    let tree = TempTree::new("notemplate");
    tree.write("boards/esp32-devkit/board.toml", BASE);
    tree.write("boards/esp32-devkit/partitions.csv", CSV);
    let errors = load(&tree, &Env::default()).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("boards/_template/board.toml is missing")),
        "{errors:?}"
    );
}

#[test]
fn all_problems_are_reported_together() {
    let toml = mutate("tx_pin = 1", "tx_pin = 35").replacen("schema = 1", "schema = 3", 1);
    let errors = parse(&toml).unwrap_err();
    assert!(errors.iter().any(|e| e.rule == Rule::Schema));
    assert!(errors.iter().any(|e| e.rule == Rule::Link));
}

#[test]
fn error_display_names_board_rule_and_sentence() {
    let errors = parse(&mutate("schema = 1", "schema = 2")).unwrap_err();
    assert_eq!(
        errors[0].to_string(),
        "esp32-devkit: rule 2 (schema): schema must be 1, got 2 (this checker reads schema 1 only)"
    );
}

// --- matching a detected chip ---------------------------------------------------------------------

fn facts(chip: &str, flash_mb: u32, features: &[&str]) -> DeviceFacts {
    DeviceFacts {
        chip: chip.to_owned(),
        revision: Some((3, 1)),
        flash_size: Some(flash_mb << 20),
        features: features.iter().map(|s| (*s).to_owned()).collect(),
        mac: Some("7c:bb:8a:13:d7:23".into()),
        crystal_mhz: Some(40),
    }
}

fn classic() -> DeviceFacts {
    facts(
        "esp32",
        4,
        &["WiFi", "BT", "Dual Core", "240MHz", "Coding Scheme None"],
    )
}

#[test]
fn a_classic_esp32_matches_the_devkit() {
    let registry = Registry::embedded();
    let found = registry.match_detected(&classic());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "esp32-devkit");
    assert_eq!(found[0].status, Status::Supported);
    // A larger flash still fits.
    assert_eq!(
        registry
            .match_detected(&facts("esp32", 16, &["BT", "Dual Core"]))
            .len(),
        1
    );
}

#[test]
fn unsupported_chips_get_the_chip_message() {
    let registry = Registry::embedded();
    for (chip, start) in [
        (
            "esp32s3",
            "ESP32-S3 has Bluetooth LE only, not Bluetooth Classic",
        ),
        ("esp32c3", "ESP32-C3 has Bluetooth LE only"),
        ("esp32c6", "ESP32-C6 has Bluetooth LE only"),
        ("esp32s2", "ESP32-S2 has no Bluetooth."),
        ("esp32p4", "ESP32-P4 has no radio."),
    ] {
        let Verdict::Rejected(r) = registry.classify(&facts(chip, 4, &["WiFi"])) else {
            panic!("{chip} must be refused");
        };
        assert_eq!(r.kind, RejectionKind::UnsupportedChip, "{chip}");
        assert!(r.message.starts_with(start), "{chip}: {}", r.message);
        assert!(registry.match_detected(&facts(chip, 4, &[])).is_empty());
    }
}

#[test]
fn single_core_and_bt_less_esp32_are_refused() {
    let registry = Registry::embedded();
    let Verdict::Rejected(r) =
        registry.classify(&facts("esp32", 4, &["WiFi", "BT", "Single Core"]))
    else {
        panic!("single core must be refused");
    };
    assert_eq!(r.kind, RejectionKind::SingleCore);
    assert_eq!(
        r.message,
        "This is a single-core ESP32 (ESP32-SOLO). The firmware runs its tasks on the second core and does not support it yet."
    );
    let Verdict::Rejected(r) = registry.classify(&facts("esp32", 4, &["WiFi", "Dual Core"])) else {
        panic!("no BT must be refused");
    };
    assert_eq!(r.kind, RejectionKind::NoBluetooth);
    assert_eq!(
        r.message,
        "This ESP32 has Bluetooth disabled in its eFuses."
    );
}

#[test]
fn a_supported_chip_without_a_board_file_says_so() {
    let registry = Registry::embedded();
    let Verdict::Rejected(r) = registry.classify(&facts("esp32", 2, &["WiFi", "BT", "Dual Core"]))
    else {
        panic!("2 MB flash fits no board");
    };
    assert_eq!(r.kind, RejectionKind::NoMatchingBoard);
    assert_eq!(
        r.message,
        "No board file matches this ESP32 (2 cores, 2MB flash)."
    );
}

#[test]
fn planned_boards_are_never_offered() {
    let tree = TempTree::with_repo_boards("planned");
    let second = BASE
        .replacen("id = \"esp32-devkit\"", "id = \"esp32-future\"", 1)
        .replacen("status = \"supported\"", "status = \"planned\"", 1);
    tree.write("boards/esp32-future/board.toml", &second);
    tree.write("boards/esp32-future/partitions.csv", CSV);
    let registry = load(&tree, &Env::default()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(registry.boards().len(), 2);
    assert_eq!(registry.offered().count(), 1);
    assert_eq!(registry.match_detected(&classic()).len(), 1);
    assert_eq!(registry.matrix().include.len(), 1);
}

#[test]
fn supported_boards_are_listed_before_experimental_ones() {
    let tree = TempTree::with_repo_boards("order");
    let second = BASE
        .replacen("id = \"esp32-devkit\"", "id = \"aaa-board\"", 1)
        .replacen("status = \"supported\"", "status = \"experimental\"", 1);
    tree.write("boards/aaa-board/board.toml", &second);
    tree.write("boards/aaa-board/partitions.csv", CSV);
    let registry = load(&tree, &Env::default()).unwrap_or_else(|e| panic!("{e:?}"));
    let ids: Vec<_> = registry
        .match_detected(&classic())
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, ["esp32-devkit", "aaa-board"]);
}

#[test]
fn check_device_guards_the_flash() {
    let board = Registry::embedded().get("esp32-devkit").unwrap();
    board.check_device(&classic()).unwrap();
    assert_eq!(
        board
            .check_device(&facts("esp32", 2, &["BT", "Dual Core"]))
            .unwrap_err(),
        "The flash of the connected chip is 2MB, board \"esp32-devkit\" needs at least 4MB."
    );
    assert!(board
        .check_device(&facts("esp32s3", 8, &["WiFi", "BLE"]))
        .unwrap_err()
        .starts_with("ESP32-S3 has Bluetooth LE only"));
    assert!(board
        .check_device(&facts("esp32", 4, &["BT", "Single Core"]))
        .unwrap_err()
        .contains("single-core ESP32"));
}

#[test]
fn usb_bridges_are_the_union_of_the_boards() {
    let registry = Registry::embedded();
    let bridges = registry.usb_bridges();
    let pairs: Vec<_> = bridges.iter().map(|b| (b.vid, b.pid)).collect();
    assert_eq!(
        pairs,
        [
            (0x10C4, 0xEA60),
            (0x1A86, 0x7523),
            (0x1A86, 0x55D4),
            (0x1A86, 0x5523)
        ]
    );
    assert_eq!(bridges[0].boards, ["esp32-devkit"]);
    assert_eq!(registry.boards_for_usb(0x10C4, 0xEA60).len(), 1);
    assert!(registry.boards_for_usb(0x1234, 0x5678).is_empty());
}

#[test]
fn flash_size_text_round_trips() {
    use crate::FlashSize;
    for text in ["256KB", "1MB", "4MB", "16MB", "128MB"] {
        assert_eq!(FlashSize::parse(text).unwrap().to_string(), text);
    }
    assert_eq!(FlashSize::parse("4mb").unwrap().bytes(), 4 << 20);
    assert_eq!(FlashSize::from_bytes(8 << 20).unwrap().to_string(), "8MB");
    assert!(FlashSize::parse("3MB").is_none());
    assert!(FlashSize::from_bytes(12345).is_none());
}
