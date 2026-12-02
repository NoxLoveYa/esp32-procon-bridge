//! LOG frame text (PROTOCOL.md 0x22). [`LineBuf`] is a fixed buffer that takes `core::fmt` output and
//! silently cuts it at its capacity, as `vsnprintf` into `text[121]` did in `link_logf`
//! (`LINK_LOG_MAX` 120, docs/V2-DESIGN.md F16). No allocation.
//!
//! The functions below format the LOG texts that this crate's modules decide, byte for byte as the C
//! firmware prints them: the app parses some of them (`procon-bridge <ver> ...` for the version,
//! `cfg 0xKK=V` / `cfg 0xKK rejected` for settings replies), so a changed character breaks it.
//! Formatting happens on state changes only, never per report.

use core::fmt::{self, Write};

use crate::rtcfg::RtCfg;

/// Longest LOG payload the firmware sends (`LINK_LOG_MAX`).
pub const LOG_MAX: usize = 120;

/// A text buffer of `N` bytes. Writing past `N` drops the rest without an error.
#[derive(Clone, Copy)]
pub struct LineBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

/// The buffer of one LOG frame.
pub type LogLine = LineBuf<LOG_MAX>;

impl<const N: usize> LineBuf<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// A buffer that starts with the debug build's prefix `I (<ms>) app: ` (C: `link_logf` under
    /// `PROCON_DEBUG_LOG`), so the firmware's lines interleave in order with the stack's own trace.
    pub fn debug_stamped(now_ms: u32) -> Self {
        let mut b = Self::new();
        let _ = write!(b, "I ({now_ms}) app: ");
        b
    }

    /// The bytes written so far.
    pub fn as_bytes(&self) -> &[u8] {
        self.buf.get(..self.len).unwrap_or(&[])
    }

    /// Bytes written (at most `N`).
    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// `true` when output was cut: the buffer is full.
    pub const fn is_full(&self) -> bool {
        self.len == N
    }
}

impl<const N: usize> Default for LineBuf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Debug for LineBuf<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("LineBuf")
            .field(&core::str::from_utf8(self.as_bytes()).unwrap_or("<not utf-8>"))
            .finish()
    }
}

impl<const N: usize> Write for LineBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = N - self.len;
        let take = s.len().min(room);
        if let (Some(dst), Some(src)) = (
            self.buf.get_mut(self.len..self.len + take),
            s.as_bytes().get(..take),
        ) {
            dst.copy_from_slice(src);
        }
        self.len += take;
        Ok(())
    }
}

/// Write a BD address as `XX:XX:XX:XX:XX:XX` (upper case hex).
pub fn write_addr(w: &mut impl Write, a: &[u8; 6]) -> fmt::Result {
    write!(
        w,
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        a[0], a[1], a[2], a[3], a[4], a[5]
    )
}

/// `procon-bridge <version> boot, reset reason <n>` (F05).
pub fn boot_line<const N: usize>(version: &str, reset_reason: i32) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(
        b,
        "procon-bridge {version} boot, reset reason {reset_reason}"
    );
    b
}

/// `settings: gap=<g> mode=<m> gyro=<y> sniff=<s>` (F05).
pub fn settings_line<const N: usize>(c: &RtCfg) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(
        b,
        "settings: gap={} mode={} gyro={} sniff={}",
        c.min_gap_ms, c.send_mode, c.gyro_mode, c.allow_sniff
    );
    b
}

/// `cfg 0x<KK>=<value>`: a CONFIG key was set (F79).
pub fn cfg_set_line<const N: usize>(key: u8, value: u16) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(b, "cfg 0x{key:02X}={value}");
    b
}

/// `cfg 0x<KK> rejected` (F79).
pub fn cfg_rejected_line<const N: usize>(key: u8) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(b, "cfg 0x{key:02X} rejected");
    b
}

/// `cfg 0xFF reset: gap=<g> mode=<m> gyro=<y> sniff=<s>` with the values now live (F79).
pub fn cfg_reset_line<const N: usize>(c: &RtCfg) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(
        b,
        "cfg 0xFF reset: gap={} mode={} gyro={} sniff={}",
        c.min_gap_ms, c.send_mode, c.gyro_mode, c.allow_sniff
    );
    b
}

/// `bd addr XX:XX:XX:XX:XX:XX[ (differs from wanted)]` at boot (F45).
pub fn bd_addr_line<const N: usize>(actual: &[u8; 6], wanted: &[u8; 6]) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = b.write_str("bd addr ");
    let _ = write_addr(&mut b, actual);
    if actual != wanted {
        let _ = b.write_str(" (differs from wanted)");
    }
    b
}

/// `link: dropped <crc> bad-crc <hdr> bad-header <stall> stalled in 5s`, sent only when one of the
/// three is non-zero (F13). The window is the fixed text `5s`, whatever the period is set to.
pub fn link_dropped_line<const N: usize>(
    bad_crc: u32,
    bad_header: u32,
    stalled: u32,
) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(
        b,
        "link: dropped {bad_crc} bad-crc {bad_header} bad-header {stalled} stalled in 5s"
    );
    b
}

/// `command: unknown 0x<CC>` (F76).
pub fn unknown_command_line<const N: usize>(command: u8) -> LineBuf<N> {
    let mut b = LineBuf::new();
    let _ = write!(b, "command: unknown 0x{command:02X}");
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text<const N: usize>(b: &LineBuf<N>) -> &str {
        core::str::from_utf8(b.as_bytes()).unwrap()
    }

    #[test]
    fn writes_what_fits() {
        let mut b = LogLine::new();
        write!(b, "cfg 0x{:02X}={}", 1, 8).unwrap();
        assert_eq!(text(&b), "cfg 0x01=8");
        assert_eq!(b.len(), 10);
        assert!(!b.is_empty() && !b.is_full());
        b.clear();
        assert!(b.is_empty());
        assert_eq!(b.as_bytes(), b"");
    }

    #[test]
    fn cuts_at_120_bytes_without_an_error() {
        let mut b = LogLine::new();
        let long = "x".repeat(300);
        assert!(b.write_str(&long).is_ok());
        assert_eq!(b.len(), 120);
        assert!(b.is_full());
        assert_eq!(b.as_bytes(), "x".repeat(120).as_bytes());
        // a full buffer takes nothing more, and still reports success
        assert!(b.write_str("more").is_ok());
        assert_eq!(b.len(), 120);
    }

    #[test]
    fn a_write_that_straddles_the_end_keeps_the_front_part() {
        let mut b = LineBuf::<8>::new();
        write!(b, "abcde").unwrap();
        write!(b, "fghij").unwrap();
        assert_eq!(text(&b), "abcdefgh");
        let mut b = LineBuf::<0>::new();
        write!(b, "x").unwrap();
        assert!(b.is_empty());
    }

    #[test]
    fn the_formatting_machinery_cut_matches_vsnprintf_for_one_long_argument() {
        // snprintf(text, 121, "%s", s) keeps the first 120 bytes of s.
        let s: std::string::String = (0..200u8).map(|i| char::from(b'a' + i % 26)).collect();
        let mut b = LogLine::new();
        write!(b, "{s}").unwrap();
        assert_eq!(b.as_bytes(), &s.as_bytes()[..120]);
    }

    #[test]
    fn debug_build_prefix() {
        let mut b = LogLine::debug_stamped(1234);
        assert_eq!(text(&b), "I (1234) app: ");
        write!(b, "sniff pause over").unwrap();
        assert_eq!(text(&b), "I (1234) app: sniff pause over");
        // the prefix counts against the 120 bytes, as C's `text + pre`
        let mut b = LogLine::debug_stamped(u32::MAX);
        b.write_str(&"y".repeat(200)).unwrap();
        assert_eq!(b.len(), 120);
        assert_eq!(&b.as_bytes()[..20], b"I (4294967295) app: ");
    }

    #[test]
    fn boot_lines_are_the_c_texts() {
        let b: LogLine = boot_line("0.4.0", 1);
        assert_eq!(text(&b), "procon-bridge 0.4.0 boot, reset reason 1");
        let b: LogLine = boot_line("0.3.0", -1);
        assert_eq!(text(&b), "procon-bridge 0.3.0 boot, reset reason -1");
        let b: LogLine = settings_line(&RtCfg::DEFAULT);
        assert_eq!(text(&b), "settings: gap=6 mode=1 gyro=2 sniff=2");
        let b: LogLine = settings_line(&RtCfg {
            allow_sniff: 0,
            ..RtCfg::DEFAULT
        });
        assert_eq!(text(&b), "settings: gap=6 mode=1 gyro=2 sniff=0");
    }

    #[test]
    fn cfg_lines_are_the_c_texts() {
        let b: LogLine = cfg_set_line(0x01, 12);
        assert_eq!(text(&b), "cfg 0x01=12");
        let b: LogLine = cfg_set_line(0x04, 1);
        assert_eq!(text(&b), "cfg 0x04=1");
        let b: LogLine = cfg_rejected_line(0x42);
        assert_eq!(text(&b), "cfg 0x42 rejected");
        let b: LogLine = cfg_rejected_line(0x0A);
        assert_eq!(text(&b), "cfg 0x0A rejected"); // upper case hex, two digits
        let b: LogLine = cfg_reset_line(&RtCfg::DEFAULT);
        assert_eq!(text(&b), "cfg 0xFF reset: gap=6 mode=1 gyro=2 sniff=2");
    }

    #[test]
    fn address_lines_are_the_c_texts() {
        let a = [0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21];
        let b: LogLine = bd_addr_line(&a, &a);
        assert_eq!(text(&b), "bd addr 7C:BB:8A:13:D7:21");
        let mut other = a;
        other[5] = 0x23;
        let b: LogLine = bd_addr_line(&a, &other);
        assert_eq!(text(&b), "bd addr 7C:BB:8A:13:D7:21 (differs from wanted)");
        let mut s = LogLine::new();
        write_addr(&mut s, &[0, 1, 0xAB, 0xCD, 0xEF, 0xFF]).unwrap();
        assert_eq!(text(&s), "00:01:AB:CD:EF:FF");
    }

    #[test]
    fn link_and_command_lines_are_the_c_texts() {
        let b: LogLine = link_dropped_line(3, 0, 12);
        assert_eq!(
            text(&b),
            "link: dropped 3 bad-crc 0 bad-header 12 stalled in 5s"
        );
        let b: LogLine = unknown_command_line(0x03);
        assert_eq!(text(&b), "command: unknown 0x03");
    }

    #[test]
    fn the_longest_texts_fit_in_a_log_frame() {
        let b: LogLine = link_dropped_line(u32::MAX, u32::MAX, u32::MAX);
        assert!(!b.is_full());
        let c = RtCfg {
            min_gap_ms: u16::MAX,
            send_mode: 255,
            gyro_mode: 255,
            allow_sniff: 255,
        };
        let b: LogLine = cfg_reset_line(&c);
        assert!(b.len() < LOG_MAX);
    }
}
