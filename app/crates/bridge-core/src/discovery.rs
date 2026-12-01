//! Device discovery (design section 7.4): known pads, ESP32 USB-serial ports, `parse_vidpid`. Port of
//! `find_pads`, `_is_esp_port`, `autopick_port`, `list_devices` and `parse_vidpid` in the Python bridge.
//!
//! Pads: the HID side lives in [`crate::hid`] (`find_pads`, `HidBackend`); this module adds the lists the
//! UI shows ([`PadInfo`]). Ports: [`PortLister`] is `serialport::available_ports()`, which only reads
//! the registry / sysfs and never opens a port.

use std::sync::OnceLock;

use procon_boards::Registry;
use serde::Serialize;

use crate::hid::{find_pads, Bus, HidEntry};
use crate::parse::{is_no_rumble, known_format};
use crate::settings::{Devices, PortId};

/// The USB-serial chips the boards of the registry list (`usb.bridges` of every `boards/<id>/board.toml`):
/// CP210x (10C4:EA60), CH340 (1A86:7523) and the CH9102 family today. This replaced the Python
/// `SERIAL_VIDPIDS` list, so a new board's chip is a data change.
pub fn serial_vidpids() -> &'static [(u16, u16)] {
    static IDS: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
    IDS.get_or_init(|| {
        Registry::embedded()
            .usb_bridges()
            .into_iter()
            .map(|c| (c.vid, c.pid))
            .collect()
    })
}
/// Python `SERIAL_HINTS`: words of a USB-serial chip's name.
pub const SERIAL_HINTS: &[&str] = &["cp210", "ch340", "ch341", "silicon labs", "wch"];

/// `VVVV:PPPP` in hex, optional `0x` prefixes and blanks (Python `parse_vidpid`).
pub fn parse_vidpid(text: &str) -> Result<(u16, u16), String> {
    let err = || "expected VVVV:PPPP in hex, e.g. 054C:0CE6".to_string();
    let (a, b) = text.split_once(':').ok_or_else(err)?;
    let part = |s: &str| -> Result<u16, String> {
        let s = s.trim();
        let s = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        if s.is_empty() || s.len() > 4 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(err());
        }
        u16::from_str_radix(s, 16).map_err(|_| err())
    };
    Ok((part(a)?, part(b)?))
}

// ------------------------------------------------------------------- pads

/// A controller the UI can list and `select_pad` takes (`PadInfo` of `src/api.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PadInfo {
    /// The HID path: what `select_pad` takes.
    pub path: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub bus: PadBus,
}

/// `"usb"` or `"bluetooth"`; an unknown bus is shown as USB (the pad's reports decide later).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PadBus {
    Usb,
    Bluetooth,
}

impl PadBus {
    pub fn from_bus(bus: Bus) -> PadBus {
        match bus {
            Bus::Bluetooth => PadBus::Bluetooth,
            Bus::Usb | Bus::Unknown => PadBus::Usb,
        }
    }

    pub fn from_bluetooth(bluetooth: bool) -> PadBus {
        if bluetooth {
            PadBus::Bluetooth
        } else {
            PadBus::Usb
        }
    }
}

impl From<&HidEntry> for PadInfo {
    fn from(e: &HidEntry) -> PadInfo {
        PadInfo {
            path: e.path.clone(),
            name: e.name(),
            vid: e.vid,
            pid: e.pid,
            bus: PadBus::from_bus(e.bus),
        }
    }
}

/// The pads the bridge could open now, best first (known IDs only, or `vidpid` only).
pub fn pad_candidates(entries: &[HidEntry], vidpid: Option<(u16, u16)>) -> Vec<PadInfo> {
    find_pads(entries, vidpid)
        .into_iter()
        .map(PadInfo::from)
        .collect()
}

// ------------------------------------------------------------------ ports

/// One serial port as the OS lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortEntry {
    /// `COM5`, `/dev/ttyUSB0`: what is opened and what `select_port` takes.
    pub name: String,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    /// USB serial number string, when the chip has one (CP2102N does, most CH340 do not).
    pub serial: Option<String>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

impl PortEntry {
    /// The text shown for the port (product name, else manufacturer, else a generic word).
    pub fn description(&self) -> String {
        self.product
            .clone()
            .or_else(|| self.manufacturer.clone())
            .unwrap_or_else(|| "Serial port".to_string())
    }

    pub fn vidpid(&self) -> Option<(u16, u16)> {
        Some((self.vid?, self.pid?))
    }

    /// Python `_is_esp_port`: a USB-serial chip the ESP32 boards use, by name or by VID:PID.
    pub fn is_likely_esp(&self) -> bool {
        let text = format!(
            "{} {} {}",
            self.description(),
            self.manufacturer.as_deref().unwrap_or(""),
            self.product.as_deref().unwrap_or("")
        )
        .to_lowercase();
        if SERIAL_HINTS.iter().any(|h| text.contains(h)) {
            return true;
        }
        self.vidpid()
            .is_some_and(|id| serial_vidpids().contains(&id))
    }

    /// What `devices.last_port` stores.
    pub fn port_id(&self) -> PortId {
        PortId {
            name: self.name.clone(),
            vid: self.vid,
            pid: self.pid,
            serial: self.serial.clone(),
        }
    }
}

/// A serial port for the UI (`PortInfo` of `src/api.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PortInfo {
    pub name: String,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub description: String,
    pub serial: Option<String>,
}

impl From<&PortEntry> for PortInfo {
    fn from(p: &PortEntry) -> PortInfo {
        PortInfo {
            name: p.name.clone(),
            vid: p.vid,
            pid: p.pid,
            description: p.description(),
            serial: p.serial.clone(),
        }
    }
}

/// Where the list of serial ports comes from.
pub trait PortLister: Send {
    fn list(&mut self) -> Result<Vec<PortEntry>, String>;
}

/// `serialport::available_ports()`: reads the registry (Windows SetupAPI), never opens a port.
#[derive(Debug, Default, Clone, Copy)]
pub struct SerialportLister;

impl PortLister for SerialportLister {
    fn list(&mut self) -> Result<Vec<PortEntry>, String> {
        let ports = serialport::available_ports().map_err(|e| e.to_string())?;
        let mut out: Vec<PortEntry> = ports
            .into_iter()
            .map(|p| match p.port_type {
                serialport::SerialPortType::UsbPort(u) => PortEntry {
                    name: p.port_name,
                    vid: Some(u.vid),
                    pid: Some(u.pid),
                    serial: u.serial_number,
                    manufacturer: u.manufacturer,
                    product: u.product,
                },
                other => PortEntry {
                    name: p.port_name,
                    vid: None,
                    pid: None,
                    serial: None,
                    manufacturer: None,
                    product: match other {
                        serialport::SerialPortType::PciPort => Some("PCI serial port".to_string()),
                        serialport::SerialPortType::BluetoothPort => {
                            Some("Bluetooth serial port".to_string())
                        }
                        _ => None,
                    },
                },
            })
            .collect();
        out.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        Ok(out)
    }
}

/// `COM2` before `COM10`.
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| {
        let i = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
        (s[..i].to_string(), s[i..].parse::<u32>().unwrap_or(0))
    };
    split(a).cmp(&split(b))
}

/// The ports that look like an ESP32 board's USB-serial chip (Python `autopick_port` filter).
pub fn find_esp_ports(ports: &[PortEntry]) -> Vec<&PortEntry> {
    ports.iter().filter(|p| p.is_likely_esp()).collect()
}

/// What [`choose_port`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortChoice<'a> {
    /// Open this one.
    Chosen(&'a PortEntry),
    /// The user picked a port that is not plugged in.
    Missing(String),
    /// No explicit pick, no remembered port, and several candidates: the UI asks.
    Ambiguous(Vec<&'a PortEntry>),
    /// No candidate at all.
    None,
}

/// Design section 7.4: the explicit `devices.port`; else the remembered `last_port` (VID:PID plus USB
/// serial number first, then the name, which must not belong to another chip); else exactly one
/// candidate; else ask.
pub fn choose_port<'a>(devices: &Devices, ports: &'a [PortEntry]) -> PortChoice<'a> {
    if let Some(name) = &devices.port {
        return match ports.iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
            Some(p) => PortChoice::Chosen(p),
            None => PortChoice::Missing(name.clone()),
        };
    }
    if let Some(last) = &devices.last_port {
        if let Some(serial) = &last.serial {
            if let Some(p) = ports.iter().find(|p| {
                p.serial.as_ref() == Some(serial) && p.vid == last.vid && p.pid == last.pid
            }) {
                return PortChoice::Chosen(p);
            }
        }
        let same_chip = |p: &PortEntry| {
            (last.vid.is_none() || p.vid == last.vid) && (last.pid.is_none() || p.pid == last.pid)
        };
        if let Some(p) = ports
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&last.name) && same_chip(p))
        {
            return PortChoice::Chosen(p);
        }
    }
    let mut candidates = find_esp_ports(ports);
    match candidates.len() {
        0 => PortChoice::None,
        1 => PortChoice::Chosen(candidates.remove(0)),
        _ => PortChoice::Ambiguous(candidates),
    }
}

// ------------------------------------------------------------- list output

/// Python `list_devices`: the text of `headless --list` (and a support dump).
pub fn describe_devices(hid: &[HidEntry], ports: &[PortEntry]) -> Vec<String> {
    let mut out = vec!["HID game controllers:".to_string()];
    let mut seen: Vec<(u16, u16, &str)> = Vec::new();
    for e in hid {
        if known_format(e.vid, e.pid).is_none() && !e.is_gamepad() {
            continue;
        }
        let ident = (e.vid, e.pid, e.path.as_str());
        if seen.contains(&ident) {
            continue;
        }
        seen.push(ident);
        out.push(format!(
            "  {:04X}:{:04X}  {}  [{}]  usage {:02X}/{:02X}  {}{}{}",
            e.vid,
            e.pid,
            e.product
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("(unnamed)"),
            match known_format(e.vid, e.pid) {
                Some(f) => format!("{f} layout"),
                None => "unknown layout: use --vidpid/--format".to_string(),
            },
            e.usage_page,
            e.usage,
            e.manufacturer.as_deref().unwrap_or(""),
            match e.bus {
                Bus::Unknown => "",
                Bus::Usb => "  (USB)",
                Bus::Bluetooth => "  (Bluetooth)",
            },
            if is_no_rumble(e.vid, e.pid) {
                "  (no rumble motors)"
            } else {
                ""
            }
        ));
    }
    if out.len() == 1 {
        out.push("  (none found)".to_string());
    }
    out.push("Serial ports:".to_string());
    if ports.is_empty() {
        out.push("  (none found)".to_string());
    }
    for p in ports {
        let id = match p.vidpid() {
            Some((v, i)) => format!("USB VID:PID={v:04X}:{i:04X}"),
            None => String::new(),
        };
        out.push(format!(
            "  {}  {}  {}{}",
            p.name,
            p.description(),
            id,
            if p.is_likely_esp() {
                "   <- likely ESP32 USB-serial"
            } else {
                ""
            }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(name: &str, vid: u16, pid: u16, serial: Option<&str>, product: &str) -> PortEntry {
        PortEntry {
            name: name.to_string(),
            vid: Some(vid),
            pid: Some(pid),
            serial: serial.map(str::to_string),
            manufacturer: None,
            product: Some(product.to_string()),
        }
    }

    fn cp210x(name: &str, serial: Option<&str>) -> PortEntry {
        port(
            name,
            0x10C4,
            0xEA60,
            serial,
            "Silicon Labs CP210x USB to UART Bridge",
        )
    }

    #[test]
    fn parse_vidpid_accepts_hex_with_optional_prefixes_and_blanks() {
        assert_eq!(parse_vidpid("054c:0ce6"), Ok((0x054C, 0x0CE6)));
        assert_eq!(parse_vidpid("0x1B1C:0x3A2A"), Ok((0x1B1C, 0x3A2A)));
        assert_eq!(parse_vidpid(" 54c : ce6 "), Ok((0x54C, 0xCE6)));
        for bad in [
            "",
            "054C",
            "054C:",
            ":0CE6",
            "054C:0CE6:1",
            "zzzz:0001",
            "12345:0001",
        ] {
            assert!(parse_vidpid(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_port_candidates_are_the_usb_bridges_of_the_board_registry() {
        // The four chips the Python bridge knew; they now come from `boards/esp32-devkit/board.toml`.
        let ids = serial_vidpids();
        for want in [
            (0x10C4, 0xEA60),
            (0x1A86, 0x7523),
            (0x1A86, 0x55D4),
            (0x1A86, 0x5523),
        ] {
            assert!(
                ids.contains(&want),
                "{want:04X?} is missing from {ids:04X?}"
            );
        }
        assert!(
            !ids.contains(&(0x0403, 0x6001)),
            "FTDI is not a listed bridge"
        );
    }

    #[test]
    fn esp_boards_are_recognised_by_chip_id_or_by_name() {
        assert!(cp210x("COM5", None).is_likely_esp());
        assert!(port("COM6", 0x1A86, 0x7523, None, "USB-SERIAL CH340").is_likely_esp());
        assert!(port("COM7", 0x1A86, 0x55D4, None, "USB Single Serial").is_likely_esp());
        assert!(port("COM8", 0x1A86, 0x5523, None, "whatever").is_likely_esp());
        // a name hint without a known VID:PID
        assert!(port("COM9", 0x1234, 0x0001, None, "Some CH341 adapter").is_likely_esp());
        // an unrelated device, and a port with no USB data
        assert!(!port("COM1", 0x0403, 0x6001, None, "USB Serial Port").is_likely_esp());
        let bt = PortEntry {
            name: "COM3".into(),
            vid: None,
            pid: None,
            serial: None,
            manufacturer: None,
            product: Some("Bluetooth serial port".into()),
        };
        assert!(!bt.is_likely_esp());
    }

    #[test]
    fn exactly_one_candidate_is_picked_automatically() {
        let ports = [
            port("COM1", 0x0403, 0x6001, None, "FTDI"),
            cp210x("COM5", None),
        ];
        assert_eq!(
            choose_port(&Devices::default(), &ports),
            PortChoice::Chosen(&ports[1])
        );
        assert_eq!(
            choose_port(&Devices::default(), &ports[..1]),
            PortChoice::None
        );
        assert_eq!(choose_port(&Devices::default(), &[]), PortChoice::None);
    }

    #[test]
    fn two_candidates_need_a_decision() {
        let ports = [cp210x("COM5", None), cp210x("COM7", None)];
        assert_eq!(
            choose_port(&Devices::default(), &ports),
            PortChoice::Ambiguous(vec![&ports[0], &ports[1]])
        );
    }

    #[test]
    fn the_explicit_port_wins_and_a_missing_one_is_reported() {
        let ports = [cp210x("COM5", None), cp210x("COM7", None)];
        let mut d = Devices {
            port: Some("com7".into()),
            ..Devices::default()
        };
        assert_eq!(choose_port(&d, &ports), PortChoice::Chosen(&ports[1]));
        d.port = Some("COM9".into());
        assert_eq!(choose_port(&d, &ports), PortChoice::Missing("COM9".into()));
        // even a port that is not a likely ESP32 is used when the user says so
        let other = [port("COM1", 0x0403, 0x6001, None, "FTDI")];
        d.port = Some("COM1".into());
        assert_eq!(choose_port(&d, &other), PortChoice::Chosen(&other[0]));
    }

    #[test]
    fn the_remembered_port_is_found_again_under_a_new_name_by_serial_number() {
        let ports = [cp210x("COM5", Some("AAA")), cp210x("COM8", Some("BBB"))];
        let d = Devices {
            last_port: Some(PortId {
                name: "COM3".into(),
                vid: Some(0x10C4),
                pid: Some(0xEA60),
                serial: Some("BBB".into()),
            }),
            ..Devices::default()
        };
        assert_eq!(choose_port(&d, &ports), PortChoice::Chosen(&ports[1]));
    }

    #[test]
    fn a_remembered_port_without_a_serial_number_is_matched_by_name_and_chip() {
        let ports = [
            cp210x("COM5", None),
            port("COM3", 0x1A86, 0x7523, None, "CH340"),
            cp210x("COM3x", None),
        ];
        let id = |name: &str, vid, pid| Devices {
            last_port: Some(PortId {
                name: name.into(),
                vid: Some(vid),
                pid: Some(pid),
                serial: None,
            }),
            ..Devices::default()
        };
        assert_eq!(
            choose_port(&id("COM3", 0x1A86, 0x7523), &ports),
            PortChoice::Chosen(&ports[1])
        );
        // The name is now another chip (Windows renumbered): do not pick it; fall back to the rule
        // "exactly one candidate" which is ambiguous here.
        assert!(matches!(
            choose_port(&id("COM3", 0x10C4, 0xEA60), &ports),
            PortChoice::Ambiguous(_)
        ));
    }

    #[test]
    fn ports_sort_naturally() {
        let mut v = vec!["COM10", "COM2", "COM1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["COM1", "COM2", "COM10"]);
    }

    #[test]
    fn the_listing_text_marks_the_likely_esp32() {
        let hid = [HidEntry {
            path: "p".into(),
            vid: 0x1B1C,
            pid: 0x3A29,
            product: Some("SCUF Receiver".into()),
            manufacturer: Some("Corsair".into()),
            usage_page: 1,
            usage: 5,
            bus: Bus::Usb,
        }];
        let text = describe_devices(&hid, &[cp210x("COM5", None)]).join("\n");
        assert!(text.contains("1B1C:3A29  SCUF Receiver  [dualsense layout]  usage 01/05  Corsair  (USB)  (no rumble motors)"), "{text}");
        assert!(text.contains("COM5  Silicon Labs CP210x USB to UART Bridge  USB VID:PID=10C4:EA60   <- likely ESP32 USB-serial"), "{text}");
        assert!(describe_devices(&[], &[])
            .join("\n")
            .contains("(none found)"));
    }

    #[test]
    fn the_system_lister_only_reads_the_port_list() {
        // `available_ports` reads the registry: it must work on a machine with any ports, and never
        // open one. Whatever it returns, every entry has a name.
        let ports = SerialportLister.list().expect("listing ports");
        assert!(ports.iter().all(|p| !p.name.is_empty()));
    }
}
