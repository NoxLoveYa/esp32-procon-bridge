//! Wrapping clocks (docs/V2-DESIGN.md 3.6, C11).
//!
//! The C firmware keeps times as `uint32_t` microseconds or milliseconds of `esp_timer` and takes
//! every difference as `(int32_t)(a - b)`. [`Us32`] and [`Ms32`] are those values: the only
//! arithmetic they offer wraps, and a difference is always [`since`](Us32::since) (signed, good for
//! spans under 35 minutes in microseconds) or [`wrapping_since`](Us32::wrapping_since) (unsigned, for
//! a span known to be non-negative). The ESP32 target has no 64-bit atomics (C11), so nothing in this
//! crate stores a 64-bit time.

#![deny(clippy::arithmetic_side_effects)]

macro_rules! wrapping_clock {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name(u32);

        impl $name {
            pub const ZERO: Self = Self(0);

            pub const fn new(value: u32) -> Self {
                Self(value)
            }

            pub const fn get(self) -> u32 {
                self.0
            }

            /// `self - earlier` as a signed value: negative when `self` is before `earlier`
            /// (C: `(int32_t)(a - b)`).
            pub const fn since(self, earlier: Self) -> i32 {
                self.0.wrapping_sub(earlier.0) as i32
            }

            /// `self - earlier` as unsigned (C: `a - b` on `uint32_t`).
            pub const fn wrapping_since(self, earlier: Self) -> u32 {
                self.0.wrapping_sub(earlier.0)
            }

            /// The time `delta` after `self`.
            pub const fn after(self, delta: u32) -> Self {
                Self(self.0.wrapping_add(delta))
            }

            /// The time `delta` before `self`.
            pub const fn before(self, delta: u32) -> Self {
                Self(self.0.wrapping_sub(delta))
            }
        }

        impl From<u32> for $name {
            fn from(value: u32) -> Self {
                Self(value)
            }
        }

        impl From<$name> for u32 {
            fn from(value: $name) -> u32 {
                value.0
            }
        }
    };
}

wrapping_clock!(
    /// Microseconds of the platform clock truncated to 32 bits (`esp_timer_get_time() as u32`).
    Us32
);
wrapping_clock!(
    /// Milliseconds of the platform clock truncated to 32 bits (C: `esp_timer_get_time() / 1000`).
    Ms32
);

impl Us32 {
    /// From the 64-bit microsecond clock, truncated.
    pub const fn from_micros(t: i64) -> Self {
        Self(t as u32)
    }
}

impl Ms32 {
    /// From the 64-bit microsecond clock: milliseconds, truncated to 32 bits.
    pub const fn from_micros(t: i64) -> Self {
        Self((t / 1000) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difference_is_signed_and_wraps() {
        assert_eq!(Us32::new(1000).since(Us32::new(0xFFFF_FFF6)), 1010);
        assert_eq!(Us32::new(5).since(Us32::new(10)), -5);
        assert_eq!(Ms32::new(0).since(Ms32::new(u32::MAX)), 1);
        assert_eq!(Us32::new(1000).wrapping_since(Us32::new(0xFFFF_FFF6)), 1010);
        assert_eq!(Us32::new(5).wrapping_since(Us32::new(10)), 0xFFFF_FFFB);
    }

    #[test]
    fn after_and_before_wrap() {
        assert_eq!(Us32::new(u32::MAX).after(2), Us32::new(1));
        assert_eq!(Ms32::new(1).before(2), Ms32::new(u32::MAX));
        assert_eq!(Us32::new(7).after(0), Us32::new(7));
    }

    #[test]
    fn from_the_64_bit_clock_truncates_like_the_c_cast() {
        assert_eq!(Us32::from_micros(0x1_0000_0005).get(), 5);
        assert_eq!(Ms32::from_micros(5_999).get(), 5);
        // 4_295_000_000 ms does not fit in 32 bits: it wraps to 4_295_000_000 - 2^32
        assert_eq!(Ms32::from_micros(4_295_000_000_000).get(), 32_704);
        assert_eq!(Ms32::from_micros(0x1_0000_0000 * 1000).get(), 0);
    }

    #[test]
    fn conversions_round_trip() {
        assert_eq!(u32::from(Us32::from(9)), 9);
        assert_eq!(Ms32::default(), Ms32::ZERO);
    }
}
