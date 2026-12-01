//! The Windows overlapped COM port with the 16-slot write ring (design section 4.5).
//!
//! `serialport` opens COM ports without `FILE_FLAG_OVERLAPPED`: synchronous I/O on one file object is
//! serialised, so a `WriteFile` from the input thread would wait behind the RX thread's pending
//! `ReadFile` (up to its timeout). This module owns the handle instead:
//!
//! - `CreateFileW("\\.\COMn", GENERIC_READ | GENERIC_WRITE, share 0, OPEN_EXISTING, FILE_FLAG_OVERLAPPED)`;
//!   share 0 is exclusive, `ERROR_ACCESS_DENIED` and sharing violations map to [`OpenError::PortBusy`];
//! - DCB 921600 8N1, no flow control, DTR and RTS low (the board is not reset by the open);
//! - `COMMTIMEOUTS`: a read returns as soon as one byte is there, or after 50 ms with none (so the
//!   decoder's stale-frame rule runs); write timeouts 0;
//! - TX: [`WinSlots`] under a [`SlotRing`]: 16 slots, each with its own `OVERLAPPED`, event and 64-byte
//!   buffer; a write copies the frame into the slot and calls `WriteFile`, `ERROR_IO_PENDING` is success;
//! - RX: [`WinReader`], its own `OVERLAPPED` and event; `CancelIoEx` on close wakes it.
//!
//! All of the crate's overlapped I/O is in this file. The `unsafe` blocks each state what keeps them
//! sound: every buffer and `OVERLAPPED` handed to the kernel lives in a `Box` that outlives the
//! operation (a pending write is cancelled and reaped before its slot is freed, or the slot is leaked).

#![allow(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use procon_protocol::BAUD;
use windows::core::{Error, PCWSTR};
use windows::Win32::Devices::Communication::{
    EscapeCommFunction, GetCommState, PurgeComm, SetCommState, SetCommTimeouts, SetupComm, CLRDTR,
    CLRRTS, COMMTIMEOUTS, DCB, NOPARITY, ONESTOPBIT, PURGE_RXABORT, PURGE_RXCLEAR, PURGE_TXABORT,
    PURGE_TXCLEAR,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING,
    ERROR_OPERATION_ABORTED, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, GENERIC_READ,
    GENERIC_WRITE, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::slots::{Poll, SlotBackend, SlotRing, SLOTS, SLOT_BYTES};
use super::{LinkCloser, LinkCounters, OpenError, OpenedLink};
use crate::io::{ByteReader, LinkLost};

/// Bytes one `ReadFile` asks for (the decoder reads at most this much per call).
pub const READ_BYTES: usize = 512;
/// How often a waiting read looks at the close flag.
const READ_WAIT_MS: u32 = 100;
/// How long dropping a slot waits for a cancelled write before it leaks the slot's memory instead.
const REAP_WAIT_MS: u32 = 500;

/// A Win32 handle closed on drop.
struct OwnedHandle(HANDLE);

// SAFETY: a Win32 handle is a process-wide kernel object reference; any thread may use it.
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned and closed exactly once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn is_code(e: &Error, code: windows::Win32::Foundation::WIN32_ERROR) -> bool {
    e.code() == code.to_hresult()
}

fn new_event() -> Result<OwnedHandle, Error> {
    // SAFETY: no pointers; a manual-reset, initially non-signalled, unnamed event.
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(OwnedHandle)
}

// ------------------------------------------------------------------ TX

struct Slot {
    overlapped: OVERLAPPED,
    event: OwnedHandle,
    buf: [u8; SLOT_BYTES],
    /// A write was started and not yet seen finished.
    started: bool,
}

// SAFETY: `OVERLAPPED` holds raw pointers only as plain data for the kernel; the slot is only ever
// used from the thread that owns the `WinSlots`.
unsafe impl Send for Slot {}

/// The Windows storage of the write ring: slot buffers, `OVERLAPPED` structures and events.
pub struct WinSlots {
    handle: Arc<OwnedHandle>,
    /// A boxed slice, never resized: the slots (and the buffers and `OVERLAPPED` structures in them) keep
    /// their addresses while a write is in flight.
    slots: Box<[Slot]>,
}

impl WinSlots {
    fn new(handle: Arc<OwnedHandle>) -> Result<Self, Error> {
        let mut slots = Vec::with_capacity(SLOTS);
        for _ in 0..SLOTS {
            slots.push(Slot {
                overlapped: OVERLAPPED::default(),
                event: new_event()?,
                buf: [0; SLOT_BYTES],
                started: false,
            });
        }
        Ok(WinSlots {
            handle,
            slots: slots.into_boxed_slice(),
        })
    }
}

impl SlotBackend for WinSlots {
    fn start(&mut self, slot: usize, data: &[u8]) -> Result<Poll, LinkLost> {
        let s = &mut self.slots[slot];
        debug_assert!(!s.started, "slot reused while its write is in flight");
        s.buf[..data.len()].copy_from_slice(data);
        s.overlapped = OVERLAPPED {
            hEvent: s.event.0,
            ..OVERLAPPED::default()
        };
        let mut written = 0u32;
        // SAFETY: `buf` and `overlapped` are in a Box owned by this struct; the slot is not touched
        // again until `poll` saw this write finish, and `Drop` cancels and reaps it first.
        let r = unsafe {
            WriteFile(
                self.handle.0,
                Some(&s.buf[..data.len()]),
                Some(&mut written),
                Some(&mut s.overlapped),
            )
        };
        match r {
            Ok(()) => Ok(Poll::Done(written as usize)),
            Err(e) if is_code(&e, ERROR_IO_PENDING) => {
                s.started = true;
                Ok(Poll::Pending)
            }
            Err(e) => Err(LinkLost(format!("serial write failed: {e}"))),
        }
    }

    fn poll(&mut self, slot: usize) -> Result<Poll, LinkLost> {
        let s = &mut self.slots[slot];
        let mut n = 0u32;
        // SAFETY: the OVERLAPPED is the one `start` gave the kernel; bWait is false: never blocks.
        let r =
            unsafe { GetOverlappedResult(self.handle.0, &raw const s.overlapped, &mut n, false) };
        match r {
            Ok(()) => {
                s.started = false;
                Ok(Poll::Done(n as usize))
            }
            Err(e) if is_code(&e, ERROR_IO_INCOMPLETE) => Ok(Poll::Pending),
            Err(e) => {
                s.started = false;
                Err(LinkLost(format!("serial write failed: {e}")))
            }
        }
    }
}

impl Drop for WinSlots {
    fn drop(&mut self) {
        // A write still in the driver would read a freed buffer: cancel each one and wait until the
        // kernel says it is done. When one never says so, leak all the slots (and their events) rather
        // than free memory the driver may still touch.
        let mut leak = false;
        // One budget for all slots: a stuck driver costs this thread REAP_WAIT_MS once, not per slot.
        let deadline = Instant::now() + Duration::from_millis(u64::from(REAP_WAIT_MS));
        for s in self.slots.iter_mut() {
            if !s.started {
                continue;
            }
            let left = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            // SAFETY: same OVERLAPPED as `start`; the waits are bounded.
            let finished = unsafe {
                let _ = CancelIoEx(self.handle.0, Some(&raw const s.overlapped));
                WaitForSingleObject(s.event.0, left) == WAIT_OBJECT_0
            };
            if !finished {
                tracing::warn!(
                    "a serial write did not finish after it was cancelled; leaking its slots"
                );
                leak = true;
            }
        }
        if leak {
            std::mem::forget(std::mem::take(&mut self.slots));
        }
    }
}

// ------------------------------------------------------------------ RX

/// The read half: one `ReadFile` at a time, waited for with the close flag in view.
pub struct WinReader {
    handle: Arc<OwnedHandle>,
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    buf: Box<[u8; READ_BYTES]>,
    closing: Arc<AtomicBool>,
}

// SAFETY: see `Slot`; the reader is used by `bridge-rx` only.
unsafe impl Send for WinReader {}

impl WinReader {
    fn new(handle: Arc<OwnedHandle>, closing: Arc<AtomicBool>) -> Result<Self, Error> {
        Ok(WinReader {
            handle,
            event: new_event()?,
            overlapped: Box::new(OVERLAPPED::default()),
            buf: Box::new([0; READ_BYTES]),
            closing,
        })
    }

    fn closed() -> LinkLost {
        LinkLost("serial link closed".to_string())
    }
}

impl ByteReader for WinReader {
    fn read(&mut self, out: &mut [u8]) -> Result<usize, LinkLost> {
        if self.closing.load(Ordering::Acquire) {
            return Err(Self::closed());
        }
        *self.overlapped = OVERLAPPED {
            hEvent: self.event.0,
            ..OVERLAPPED::default()
        };
        let want = out.len().min(READ_BYTES);
        let mut got = 0u32;
        // SAFETY: `buf` and `overlapped` are Boxes of this struct; this function does not return
        // before the read has completed or been cancelled and reaped (below).
        let r = unsafe {
            ReadFile(
                self.handle.0,
                Some(&mut self.buf[..want]),
                Some(&mut got),
                Some(&mut *self.overlapped),
            )
        };
        match r {
            Ok(()) => {}
            Err(e) if is_code(&e, ERROR_IO_PENDING) => {
                let mut cancelled = false;
                loop {
                    // SAFETY: waiting on an event this struct owns.
                    let w = unsafe { WaitForSingleObject(self.event.0, READ_WAIT_MS) };
                    if w == WAIT_OBJECT_0 {
                        break;
                    }
                    if w != WAIT_TIMEOUT {
                        // WAIT_FAILED: end the read now and reap it below.
                        // SAFETY: same OVERLAPPED as the ReadFile above.
                        unsafe {
                            let _ = CancelIoEx(self.handle.0, Some(&raw const *self.overlapped));
                        }
                        break;
                    }
                    if !cancelled && self.closing.load(Ordering::Acquire) {
                        cancelled = true;
                        // SAFETY: same OVERLAPPED as the ReadFile above.
                        unsafe {
                            let _ = CancelIoEx(self.handle.0, Some(&raw const *self.overlapped));
                        }
                    }
                }
                // SAFETY: bWait true: the read is finished or cancelled, this reaps it.
                let r = unsafe {
                    GetOverlappedResult(self.handle.0, &raw const *self.overlapped, &mut got, true)
                };
                if let Err(e) = r {
                    if is_code(&e, ERROR_OPERATION_ABORTED) && self.closing.load(Ordering::Acquire)
                    {
                        return Err(Self::closed());
                    }
                    return Err(LinkLost(format!("serial read failed: {e}")));
                }
            }
            Err(e) => return Err(LinkLost(format!("serial read failed: {e}"))),
        }
        let n = (got as usize).min(want);
        out[..n].copy_from_slice(&self.buf[..n]);
        Ok(n)
    }
}

impl Drop for WinReader {
    fn drop(&mut self) {
        // `read` never returns with an operation pending, so nothing is outstanding here.
    }
}

// ------------------------------------------------------------------ open

fn com_path(port: &str) -> String {
    if port.starts_with(r"\\") {
        port.to_string()
    } else {
        format!(r"\\.\{port}")
    }
}

fn map_open_error(port: &str, e: &Error) -> OpenError {
    if is_code(e, ERROR_ACCESS_DENIED) || is_code(e, ERROR_SHARING_VIOLATION) {
        OpenError::PortBusy {
            port: port.to_string(),
        }
    } else if is_code(e, ERROR_FILE_NOT_FOUND) || is_code(e, ERROR_PATH_NOT_FOUND) {
        OpenError::NotFound {
            port: port.to_string(),
        }
    } else {
        OpenError::Failed {
            port: port.to_string(),
            message: e.to_string(),
        }
    }
}

/// 921600 8N1, no flow control, DTR and RTS low, 50 ms read timeout.
fn configure(handle: HANDLE) -> Result<(), Error> {
    // SAFETY: the structs outlive the calls; `handle` is an open comm handle.
    unsafe {
        SetupComm(handle, 4096, 4096)?;
        let timeouts = COMMTIMEOUTS {
            ReadIntervalTimeout: u32::MAX,
            ReadTotalTimeoutMultiplier: u32::MAX,
            ReadTotalTimeoutConstant: 50,
            WriteTotalTimeoutMultiplier: 0,
            WriteTotalTimeoutConstant: 0,
        };
        SetCommTimeouts(handle, &timeouts)?;
        let mut dcb = DCB {
            DCBlength: std::mem::size_of::<DCB>() as u32,
            ..DCB::default()
        };
        GetCommState(handle, &mut dcb)?;
        dcb.BaudRate = BAUD;
        dcb.ByteSize = 8;
        dcb.Parity = NOPARITY;
        dcb.StopBits = ONESTOPBIT;
        // fBinary = 1 and every other flag 0: no parity check, no CTS/DSR/XON flow control,
        // DTR_CONTROL_DISABLE, RTS_CONTROL_DISABLE, no error char, no abort on error.
        dcb._bitfield = 1;
        SetCommState(handle, &dcb)?;
        // Explicitly low as well: pyserial `dtr=False, rts=False` does not reset the board.
        let _ = EscapeCommFunction(handle, CLRDTR);
        let _ = EscapeCommFunction(handle, CLRRTS);
        PurgeComm(
            handle,
            PURGE_RXABORT | PURGE_RXCLEAR | PURGE_TXABORT | PURGE_TXCLEAR,
        )?;
    }
    Ok(())
}

/// Open `port` exclusively, overlapped. See the module docs.
pub fn open(port: &str) -> Result<OpenedLink, OpenError> {
    let wide: Vec<u16> = com_path(port).encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(|e| map_open_error(port, &e))?;
    let handle = Arc::new(OwnedHandle(handle));
    let failed = |e: Error| OpenError::Failed {
        port: port.to_string(),
        message: e.to_string(),
    };
    configure(handle.0).map_err(failed)?;
    from_handle(handle).map_err(|e| OpenError::Failed {
        port: port.to_string(),
        message: e.to_string(),
    })
}

fn from_handle(handle: Arc<OwnedHandle>) -> Result<OpenedLink, Error> {
    let closing = Arc::new(AtomicBool::new(false));
    let counters = Arc::new(LinkCounters::new());
    let writer = SlotRing::new(WinSlots::new(Arc::clone(&handle))?, Arc::clone(&counters));
    let reader = WinReader::new(Arc::clone(&handle), Arc::clone(&closing))?;
    let cancel_handle = Arc::clone(&handle);
    let closer = LinkCloser::new(closing, move || {
        // SAFETY: cancels every pending operation of this process on a handle it still owns.
        unsafe {
            let _ = CancelIoEx(cancel_handle.0, None);
        }
    });
    Ok(OpenedLink {
        writer: Box::new(writer),
        reader: Box::new(reader),
        closer,
        counters,
    })
}

// ----------------------------------------------------------------- tests
//
// No COM port is opened. The overlapped machinery is exercised on an overlapped named pipe: its client
// end is what the link code gets, its server end is a plain blocking file the test reads and writes.

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::windows::io::FromRawHandle;
    use std::sync::atomic::AtomicU32;
    use windows::Win32::Foundation::GENERIC_ACCESS_RIGHTS;
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    static PIPE_ID: AtomicU32 = AtomicU32::new(0);

    /// `(link client end, server end as a blocking File)`.
    fn pipe(buffer: u32) -> (Arc<OwnedHandle>, File) {
        let name = format!(
            r"\\.\pipe\procon-bridge-test-{}-{}",
            std::process::id(),
            PIPE_ID.fetch_add(1, Ordering::Relaxed)
        );
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: plain calls with valid, NUL-terminated names; the handles are owned afterwards.
        unsafe {
            let server = CreateNamedPipeW(
                PCWSTR(wide.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_DUPLEX.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                buffer,
                buffer,
                0,
                None,
            );
            assert!(!server.is_invalid(), "CreateNamedPipeW failed");
            let client = CreateFileW(
                PCWSTR(wide.as_ptr()),
                (GENERIC_ACCESS_RIGHTS(GENERIC_READ.0 | GENERIC_WRITE.0)).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
            .expect("client open");
            let _ = ConnectNamedPipe(server, None); // ERROR_PIPE_CONNECTED: already connected
            (
                Arc::new(OwnedHandle(client)),
                File::from_raw_handle(server.0),
            )
        }
    }

    fn link_over(handle: &Arc<OwnedHandle>) -> OpenedLink {
        from_handle(Arc::clone(handle)).expect("link")
    }

    #[test]
    fn com_paths_get_the_device_prefix() {
        assert_eq!(com_path("COM5"), r"\\.\COM5");
        assert_eq!(com_path("COM12"), r"\\.\COM12");
        assert_eq!(com_path(r"\\.\COM5"), r"\\.\COM5");
    }

    #[test]
    fn bytes_written_by_the_link_arrive_whole_and_in_order() {
        let (client, mut server) = pipe(4096);
        let mut link = link_over(&client);
        for n in 0..40u8 {
            link.writer.write(&[n; 9]).unwrap();
        }
        let mut got = vec![0u8; 40 * 9];
        server.read_exact(&mut got).unwrap();
        for (n, chunk) in got.chunks(9).enumerate() {
            assert_eq!(chunk, &[n as u8; 9]);
        }
        assert_eq!(link.counters.bad_writes(), 0);
    }

    #[test]
    fn the_reader_returns_what_the_other_end_sent() {
        let (client, mut server) = pipe(4096);
        let mut link = link_over(&client);
        server.write_all(b"hello esp").unwrap();
        let mut buf = [0u8; 64];
        let n = link.reader.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello esp");
    }

    #[test]
    fn a_read_in_progress_wakes_when_the_link_is_closed() {
        let (client, _server) = pipe(4096);
        let link = link_over(&client);
        let OpenedLink {
            mut reader, closer, ..
        } = link;
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let started = Instant::now();
            let r = reader.read(&mut buf);
            (r, started.elapsed())
        });
        std::thread::sleep(Duration::from_millis(150));
        closer.close();
        let (r, took) = t.join().unwrap();
        assert!(r.is_err(), "a closed link ends the read with an error");
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert!(closer.is_closing());
    }

    #[test]
    fn a_full_pipe_never_blocks_a_write_and_dropping_the_link_reaps_what_is_pending() {
        // 64-byte pipe buffers: the server does not read, so writes pile up in the slots.
        let (client, mut server) = pipe(64);
        let mut link = link_over(&client);
        let started = Instant::now();
        let mut sent = 0u32;
        let mut lost = false;
        for n in 0..100u8 {
            match link.writer.write(&[n; 9]) {
                Ok(()) => sent += 1,
                Err(_) => {
                    lost = true;
                    break;
                }
            }
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "writes waited for the driver: {:?}",
            started.elapsed()
        );
        // Either the pipe took them all (large internal quota) or slots held them: both are fine; what
        // matters is that nothing waited, and that the drop below neither hangs nor frees live memory.
        let counters = Arc::clone(&link.counters);
        let stuck = counters.stuck_writes();
        drop(link);
        let t = Instant::now();
        drop(client);
        assert!(t.elapsed() < Duration::from_secs(2));
        // Whatever reached the other end are whole frames of one value each, in sending order.
        let mut rest = Vec::new();
        let _ = server.read_to_end(&mut rest);
        assert_eq!(rest.len() % 9, 0, "a frame was cut");
        let mut last = None;
        for frame in rest.chunks(9) {
            assert!(frame.iter().all(|b| *b == frame[0]));
            assert!(last.is_none_or(|l| frame[0] > l), "frames out of order");
            last = Some(frame[0]);
        }
        let _ = (sent, lost, stuck);
    }

    #[test]
    fn the_close_hook_is_safe_to_call_twice_and_with_nothing_pending() {
        let (client, _server) = pipe(4096);
        let link = link_over(&client);
        link.closer.close();
        link.closer.close();
        assert!(link.closer.is_closing());
    }
}
