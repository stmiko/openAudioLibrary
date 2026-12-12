//! Numeric conversions that may lose precision or clamp to the target range, with their
//! rationale.
//!
//! From floating point to integer, Rust rounds to zero with `as` and saturates: NaN becomes
//! 0, values outside the range become the smallest or largest value of the target (Rust
//! Reference, “Numeric cast”). The `saturating_*` functions rely on it.

/// Integer as `f64`. Exactly up to 2^53; frame counters at 48 kHz achieve this only after
/// more than 5900 years, file sizes only at 8 PiB.
#[expect(
    clippy::cast_precision_loss,
    reason = "Exakt bis 2^53, siehe Doku-Kommentar"
)]
pub fn f64_from_u64(value: u64) -> f64 {
    value as f64
}

/// Integer as `f64`; as [`f64_from_u64`].
#[expect(
    clippy::cast_precision_loss,
    reason = "Exakt bis 2^53, siehe Doku-Kommentar von f64_from_u64"
)]
pub fn f64_from_usize(value: usize) -> f64 {
    value as f64
}

/// Integer as `f32`. Exactly up to 2^24; for pixels, counters and portions of the display
/// that remain below.
#[expect(
    clippy::cast_precision_loss,
    reason = "Exakt bis 2^24, siehe Doku-Kommentar"
)]
pub fn f32_from_usize(value: usize) -> f32 {
    value as f32
}

/// Integer as `f32`; as [`f32_from_usize`].
#[expect(
    clippy::cast_precision_loss,
    reason = "Exakt bis 2^24, siehe Doku-Kommentar"
)]
pub fn f32_from_u32(value: u32) -> f32 {
    value as f32
}

/// Sample as `f32`. Exactly up to 2^24 amount; 16- and 24-bit samples remain below, at 32
/// bits the lowest bits are lost.
#[expect(
    clippy::cast_precision_loss,
    reason = "Exakt bis 2^24, siehe Doku-Kommentar"
)]
pub fn f32_from_i32(value: i32) -> f32 {
    value as f32
}

/// Rounded to the nearest `f32` value; for display and signal level, the accuracy of `f32`
/// (24-bit mantissa) is sufficient.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Rundung auf f32 ist hier gewollt, siehe Doku-Kommentar"
)]
pub fn f32_from_f64(value: f64) -> f32 {
    value as f32
}

/// Share `part / whole` as `f32`; 0 if `whole` is 0.
pub fn fraction(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        0.0
    } else {
        f32_from_f64(f64_from_u64(part) / f64_from_u64(whole))
    }
}

/// Rounded to zero on `u64` and saturated (see module documentary).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Sättigende Umwandlung, siehe Modul-Doku"
)]
pub fn saturating_u64(value: f64) -> u64 {
    value as u64
}

/// Rounded to zero on `usize` and saturated (see module documentary).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Sättigende Umwandlung, siehe Modul-Doku"
)]
pub fn saturating_usize(value: f64) -> usize {
    value as usize
}

/// Rounded to zero on `u32` and saturated (see module documentary).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Sättigende Umwandlung, siehe Modul-Doku"
)]
pub fn saturating_u32(value: f64) -> u32 {
    value as u32
}

/// Rounded to zero on `i32` and saturated (see module documentary).
#[expect(
    clippy::cast_possible_truncation,
    reason = "Sättigende Umwandlung, siehe Modul-Doku"
)]
pub fn saturating_i32(value: f64) -> i32 {
    value as i32
}

/// Rounded to zero on `i16` and saturated (see module documentary).
#[expect(
    clippy::cast_possible_truncation,
    reason = "Sättigende Umwandlung, siehe Modul-Doku"
)]
pub fn saturating_i16(value: f64) -> i16 {
    value as i16
}

/// Size of a value in bytes as `u32` as Windows calls expect them. Applies only to
/// structures and values that are much smaller than 4 GiB.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Nur für Windows-Strukturen und -Werte weit unter 4 GiB"
)]
pub fn size_u32<T>(value: &T) -> u32 {
    std::mem::size_of_val(value) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_to_integer_saturates_and_maps_nan_to_zero() {
        assert_eq!(saturating_u64(-1.5), 0);
        assert_eq!(saturating_u64(f64::NAN), 0);
        assert_eq!(saturating_u64(f64::INFINITY), u64::MAX);
        assert_eq!(saturating_usize(2.9), 2);
        assert_eq!(saturating_u32(1e12), u32::MAX);
        assert_eq!(saturating_i32(-1e12), i32::MIN);
        assert_eq!(saturating_i16(40_000.0), i16::MAX);
        assert_eq!(saturating_i16(-40_000.0), i16::MIN);
    }

    #[test]
    fn integer_to_float_is_exact_in_the_documented_range() {
        assert_eq!(f64_from_u64(1 << 53), 9_007_199_254_740_992.0);
        assert_eq!(f32_from_usize(1 << 24), 16_777_216.0);
        assert_eq!(f32_from_i32(-(1 << 23)), -8_388_608.0);
        assert!((fraction(1, 4) - 0.25).abs() < f32::EPSILON);
        assert!(fraction(1, 0).abs() < f32::EPSILON);
    }
}
