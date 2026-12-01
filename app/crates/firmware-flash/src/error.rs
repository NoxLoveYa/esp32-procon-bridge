//! Errors of the flash job. `Display` is a sentence the UI can show as it is.

use std::path::PathBuf;

/// Advice for a board the ROM loader does not answer.
pub const BOOT_HINT: &str = "Hold BOOT, tap EN, release BOOT, then Retry.";

/// Everything that can stop a flash.
#[derive(Debug, thiserror::Error)]
pub enum FlashError {
    /// A firmware file or folder cannot be read.
    #[error("Cannot read {}: {source}", path.display())]
    ReadFile {
        /// The file or folder.
        path: PathBuf,
        /// The OS error.
        source: std::io::Error,
    },
    /// `manifest.json` is malformed or does not match the fixed layout.
    #[error("Firmware manifest rejected: {0}")]
    Manifest(String),
    /// An image fails a check (checksum, magic, size, partition table).
    #[error("Firmware image rejected: {0}")]
    BadImage(String),
    /// The flash plan breaks a rule (for example it would touch the NVS range).
    #[error("Flash plan rejected: {0}")]
    Plan(String),
    /// The port is not a USB serial port, so it cannot be an ESP32 USB-serial chip.
    #[error("{port} is not a USB serial port (is the ESP32 plugged in?)")]
    NotUsbPort {
        /// Port name.
        port: String,
    },
    /// Another program holds the port.
    #[error(
        "{port} is busy. Close the program that uses it (a serial monitor, PlatformIO, \
         the Arduino IDE, another flasher or the headless bridge) and retry."
    )]
    PortBusy {
        /// Port name.
        port: String,
    },
    /// The port cannot be opened for another reason.
    #[error("Cannot open {port}: {message}")]
    PortOpen {
        /// Port name.
        port: String,
        /// Driver message.
        message: String,
    },
    /// The ROM loader did not answer.
    #[error("Cannot talk to the ESP32 ROM loader ({message}). {BOOT_HINT}")]
    Connect {
        /// Driver message.
        message: String,
    },
    /// The connected chip cannot take the image of the chosen board (another family, a chip with
    /// no Bluetooth Classic, another core count, too little flash). The text is the sentence of
    /// `procon-boards` as it is; nothing was written.
    #[error("{0}")]
    Device(String),
    /// No board of the registry has this id.
    #[error("Board {id:?} is not known to this app (known boards: {known}).")]
    UnknownBoard {
        /// Id that was asked for.
        id: String,
        /// Ids of the registry, comma separated.
        known: String,
    },
    /// The chip could not be read after the ROM loader answered.
    #[error("Cannot read the chip information: {0}")]
    Detect(String),
    /// Staging a bundle failed (`stage` example): missing or conflicting builds, a file that
    /// cannot be written.
    #[error("Cannot stage the firmware: {0}")]
    Stage(String),
    /// Erasing the NVS range failed.
    #[error("Erasing the pairing and settings failed: {0}")]
    Erase(String),
    /// Writing failed; the board stays in the ROM loader and a retry can succeed.
    #[error("Writing the firmware failed: {0}. Nothing is lost: retry the flash.")]
    Write(String),
    /// The flash read back differently from what was written.
    #[error("The written firmware does not match (verify failed). Retry the flash.")]
    Verify,
}

impl FlashError {
    /// The BOOT/EN advice when it applies (sync failure), for a separate hint line in the UI.
    pub fn board_hint(&self) -> Option<&'static str> {
        matches!(self, FlashError::Connect { .. }).then_some(BOOT_HINT)
    }

    /// Stable id for the UI and tests.
    pub fn kind(&self) -> &'static str {
        match self {
            FlashError::ReadFile { .. } => "read-file",
            FlashError::Manifest(_) => "manifest",
            FlashError::BadImage(_) => "bad-image",
            FlashError::Plan(_) => "plan",
            FlashError::NotUsbPort { .. } => "not-usb-port",
            FlashError::PortBusy { .. } => "port-busy",
            FlashError::PortOpen { .. } => "port-open",
            FlashError::Connect { .. } => "connect",
            FlashError::Device(_) => "device-refused",
            FlashError::UnknownBoard { .. } => "unknown-board",
            FlashError::Detect(_) => "detect",
            FlashError::Stage(_) => "stage",
            FlashError::Erase(_) => "erase",
            FlashError::Write(_) => "write",
            FlashError::Verify => "verify",
        }
    }
}

/// Failure while the ROM loader is being reached: a sync failure (wrong boot mode, timeout, no
/// auto-reset). The chip is not forced, so there is no chip mismatch here: whether the chip
/// fits the board is the job of `Board::check_device`.
pub(crate) fn classify_connect(err: espflash::Error) -> FlashError {
    FlashError::Connect {
        message: err.to_string(),
    }
}

/// Failure after the connection was established.
pub(crate) fn classify_write(err: espflash::Error) -> FlashError {
    match err {
        espflash::Error::VerifyFailed => FlashError::Verify,
        other => FlashError::Write(other.to_string()),
    }
}

/// Failure to open the COM port.
pub(crate) fn classify_open(port: &str, err: &serialport::Error) -> FlashError {
    let text = err.description.to_ascii_lowercase();
    let busy = matches!(
        err.kind,
        serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied)
    ) || text.contains("denied")
        || text.contains("busy");
    if busy {
        FlashError::PortBusy {
            port: port.to_string(),
        }
    } else {
        FlashError::PortOpen {
            port: port.to_string(),
            message: err.description.clone(),
        }
    }
}
