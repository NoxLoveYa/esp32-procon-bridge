//! Errors of the protocol crate.

use thiserror::Error;

/// Encoding or parsing failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    /// A frame payload is limited to 255 bytes.
    #[error("payload must be 0..255 bytes, got {0}")]
    PayloadTooLong(usize),
    /// The caller's output array cannot hold the frame.
    #[error("output buffer holds {got} bytes, the frame needs {needed}")]
    BufferTooSmall { needed: usize, got: usize },
    /// A payload that must have an exact length does not.
    #[error("{what} payload must be {expected} bytes, got {got}")]
    BadLength {
        what: &'static str,
        expected: usize,
        got: usize,
    },
    /// A payload shorter than its fixed fields.
    #[error("{what} payload needs at least {need} bytes, got {got}")]
    TooShort {
        what: &'static str,
        need: usize,
        got: usize,
    },
    /// An INFO value outside what `docs/PROTOCOL.md` allows (board id, build tag, reserved bits).
    #[error("INFO: {0}")]
    BadInfo(&'static str),
}
