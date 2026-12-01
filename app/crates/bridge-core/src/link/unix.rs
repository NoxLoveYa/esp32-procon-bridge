//! The Linux/macOS link on `serialport`'s tty port (design section 4.5): the port is cloned into a reader
//! and a writer; reads and writes on a tty file descriptor do not serialise each other, so the crate
//! builds and its link tests run on Linux.
//!
//! Only `serialport`'s portable API is used, which is why this module also compiles in the Windows test
//! build (nothing opens a port there). Writes are plain blocking `write_all` calls with a short timeout:
//! a tty accepts 50 bytes into its kernel buffer at once, and a full buffer is reported, never waited out.

use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use procon_protocol::BAUD;
use serialport::SerialPort;

use super::{LinkCloser, LinkCounters, OpenError, OpenedLink};
use crate::io::{ByteReader, FrameWriter, LinkLost};

/// A read returns after this long with no byte, so the decoder's stale-frame rule runs.
pub const READ_TIMEOUT: Duration = Duration::from_millis(50);
/// A write that cannot enter the kernel buffer within this long counts as a bad write.
pub const WRITE_TIMEOUT: Duration = Duration::from_millis(2);

/// The write half.
pub struct TtyWriter {
    port: Box<dyn SerialPort>,
    counters: Arc<LinkCounters>,
}

impl FrameWriter for TtyWriter {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost> {
        match self.port.write(bytes) {
            Ok(n) if n == bytes.len() => Ok(()),
            Ok(_) => {
                self.counters.count_bad_write();
                Ok(())
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                self.counters.count_bad_write();
                Ok(())
            }
            Err(e) => Err(LinkLost(format!("serial write failed: {e}"))),
        }
    }
}

/// The read half.
pub struct TtyReader {
    port: Box<dyn SerialPort>,
    closing: Arc<AtomicBool>,
}

impl ByteReader for TtyReader {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, LinkLost> {
        if self.closing.load(Ordering::Acquire) {
            return Err(LinkLost("serial link closed".to_string()));
        }
        match self.port.read(buf) {
            Ok(n) => Ok(n),
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => Ok(0),
            Err(e) => Err(LinkLost(format!("serial read failed: {e}"))),
        }
    }
}

fn map_error(port: &str, e: &serialport::Error) -> OpenError {
    use serialport::ErrorKind as K;
    match e.kind() {
        K::NoDevice => OpenError::NotFound {
            port: port.to_string(),
        },
        K::Io(ErrorKind::PermissionDenied) => OpenError::PortBusy {
            port: port.to_string(),
        },
        K::Io(ErrorKind::NotFound) => OpenError::NotFound {
            port: port.to_string(),
        },
        _ => OpenError::Failed {
            port: port.to_string(),
            message: e.to_string(),
        },
    }
}

/// Open `port` at 921600 8N1, DTR and RTS low.
pub fn open(port: &str) -> Result<OpenedLink, OpenError> {
    let failed = |e: serialport::Error| map_error(port, &e);
    let mut p = serialport::new(port, BAUD)
        .timeout(READ_TIMEOUT)
        .open()
        .map_err(failed)?;
    // Low after the open: a glitch in between is the same as with pyserial.
    p.write_data_terminal_ready(false).map_err(failed)?;
    p.write_request_to_send(false).map_err(failed)?;
    p.clear(serialport::ClearBuffer::All).map_err(failed)?;
    let mut reader_port = p.try_clone().map_err(failed)?;
    reader_port.set_timeout(READ_TIMEOUT).map_err(failed)?;
    p.set_timeout(WRITE_TIMEOUT).map_err(failed)?;
    let closing = Arc::new(AtomicBool::new(false));
    let counters = Arc::new(LinkCounters::new());
    // The reader notices the flag within one read timeout (50 ms): no cancel call is needed.
    let closer = LinkCloser::new(Arc::clone(&closing), || {});
    Ok(OpenedLink {
        writer: Box::new(TtyWriter {
            port: p,
            counters: Arc::clone(&counters),
        }),
        reader: Box::new(TtyReader {
            port: reader_port,
            closing,
        }),
        closer,
        counters,
    })
}
