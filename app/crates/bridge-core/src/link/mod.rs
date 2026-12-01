//! The ESP32 serial link (design section 4.5): [`open_link`], [`LinkCloser`], [`OpenError`] and the
//! platform implementations. The trait pair [`FrameWriter`] and [`ByteReader`] lives in [`crate::io`] so
//! the hand-off types can name it.
//!
//! - [`win`] (Windows): an own overlapped COM port with a 16-slot write ring ([`slots`]), because
//!   `serialport` opens non-overlapped handles and a pending read would serialise every write behind it.
//! - [`unix`] (Linux, macOS): `serialport`'s tty port cloned into a reader and a writer.
//! - [`null`]: `--no-serial`, INPUT frames are encoded and dropped.
//! - `testkit::fake_serial` (feature `test-support`): the scripted ESP32 the tests talk to.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

pub use crate::io::{ByteReader, FrameWriter};

pub mod null;
pub mod slots;
// Compiled for tests on every OS: it only uses `serialport`'s portable API, so Windows CI type-checks it.
#[cfg(any(unix, test))]
pub mod unix;
#[cfg(windows)]
pub mod win;

/// Why a port did not open.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    /// Another program holds the port (Windows `ERROR_ACCESS_DENIED` / sharing violation).
    #[error("{port} is used by another program")]
    PortBusy { port: String },
    /// The port is not there (unplugged between the listing and the open).
    #[error("{port} does not exist")]
    NotFound { port: String },
    #[error("cannot open {port}: {message}")]
    Failed { port: String, message: String },
}

/// Writer-side accounting, shared with the supervisor (the `bridge-input` thread must not count into
/// anything with a lock, and the supervisor reads it once per tick).
#[derive(Debug, Default)]
pub struct LinkCounters {
    bad_writes: AtomicU64,
    stuck_writes: AtomicU64,
}

impl LinkCounters {
    pub fn new() -> Self {
        LinkCounters::default()
    }

    /// Zero or short writes so far (Python `WRITE FAILS`, `SerialLink.bad_writes`).
    pub fn bad_writes(&self) -> u64 {
        self.bad_writes.load(Ordering::Relaxed)
    }

    /// Writes dropped because their slot's earlier write never completed (a stuck driver).
    pub fn stuck_writes(&self) -> u64 {
        self.stuck_writes.load(Ordering::Relaxed)
    }

    pub(crate) fn count_bad_write(&self) {
        self.bad_writes.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn count_stuck_write(&self) {
        self.stuck_writes.fetch_add(1, Ordering::Relaxed);
    }
}

/// Closes a link from the supervisor: wakes the RX thread (a pending overlapped read is cancelled) and
/// tells it to end. Dropping the reader and the writer releases the port.
pub struct LinkCloser {
    closing: Arc<AtomicBool>,
    cancel: Box<dyn Fn() + Send + Sync>,
}

impl LinkCloser {
    /// `closing` is the flag the reader polls; `cancel` interrupts a read in progress.
    pub fn new(closing: Arc<AtomicBool>, cancel: impl Fn() + Send + Sync + 'static) -> Self {
        LinkCloser {
            closing,
            cancel: Box::new(cancel),
        }
    }

    /// Ask the reader to end. Safe to call twice.
    pub fn close(&self) {
        self.closing.store(true, Ordering::Release);
        (self.cancel)();
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    /// The flag [`close`](Self::close) sets.
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.closing)
    }
}

/// An open link: both halves, the closer and the writer's counters.
pub struct OpenedLink {
    /// Owned by `bridge-input` (handed over as `Handoff::Link`).
    pub writer: Box<dyn FrameWriter>,
    /// Owned by `bridge-rx`.
    pub reader: Box<dyn ByteReader>,
    pub closer: LinkCloser,
    pub counters: Arc<LinkCounters>,
}

/// Open `port` (`COM5`, `/dev/ttyUSB0`) at 921600 8N1 with DTR and RTS low, so the board is not reset.
pub fn open_link(port: &str) -> Result<OpenedLink, OpenError> {
    #[cfg(windows)]
    {
        win::open(port)
    }
    #[cfg(not(windows))]
    {
        unix::open(port)
    }
}

/// Opens links. The supervisor calls it through this trait so tests can hand it a fake ESP32.
pub trait LinkOpener: Send {
    fn open(&mut self, port: &str) -> Result<OpenedLink, OpenError>;
}

/// The real thing: [`open_link`].
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemLinkOpener;

impl LinkOpener for SystemLinkOpener {
    fn open(&mut self, port: &str) -> Result<OpenedLink, OpenError> {
        open_link(port)
    }
}
