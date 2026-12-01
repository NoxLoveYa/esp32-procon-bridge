//! `link::Null`, the `--no-serial` link (Python `NullLink`): INPUT frames are encoded and dropped.
//!
//! The pump encodes every frame before it calls the writer, so a null writer only has to swallow the
//! bytes; the timing of a `--no-serial` run still includes the encoding work.

use crate::io::{FrameWriter, LinkLost};

/// A writer that accepts everything and sends nothing.
#[derive(Debug, Default, Clone, Copy)]
pub struct Null;

impl FrameWriter for Null {
    fn write(&mut self, bytes: &[u8]) -> Result<(), LinkLost> {
        std::hint::black_box(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_null_writer_takes_frames_and_sends_nothing() {
        let mut n = Null;
        assert!(n.write(&procon_protocol::encode_input(&[0; 45])).is_ok());
        assert!(n.write(&[]).is_ok());
    }
}
