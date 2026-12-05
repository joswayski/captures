//! OS-native file-size formatting and Maximum file size unit conversion.
//!
//! Windows File Explorer reports binary (1,024-byte) KB/MB/GB while macOS
//! Finder and Linux GNOME Files report decimal (1,000-byte) KB/MB/GB. Keeping
//! display and Maximum file size inputs on the host file manager's base keeps
//! saved notices, estimates, history cards and `Show in Folder` in agreement
//! while persisted metadata and export APIs continue storing exact byte counts.

use serde::{Deserialize, Serialize};

/// Unit base used to format file sizes and interpret KB/MB/GB inputs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileSizeBase {
    /// 1 KB = 1,000 B (macOS Finder, Linux GNOME Files).
    Decimal,
    /// 1 KB = 1,024 B (Windows File Explorer).
    Binary,
}

impl FileSizeBase {
    /// Host file-manager convention for the compiled target OS.
    pub const NATIVE: Self = if cfg!(target_os = "windows") {
        Self::Binary
    } else {
        Self::Decimal
    };

    pub const fn factor(self) -> u64 {
        match self {
            Self::Decimal => 1_000,
            Self::Binary => 1_024,
        }
    }
}

/// Default Maximum file size limit (10 MB in the host file-manager base).
pub const DEFAULT_MAX_SIZE_BYTES: u64 =
    10 * FileSizeBase::NATIVE.factor() * FileSizeBase::NATIVE.factor();

/// Minimum screenshot Maximum file size limit (10 KB in the host base).
pub const MINIMUM_SCREENSHOT_MAX_SIZE_BYTES: u64 = 10 * FileSizeBase::NATIVE.factor();

/// Minimum recording Maximum file size limit (100 KB in the host base).
pub const MINIMUM_RECORDING_MAX_SIZE_BYTES: u64 = 100 * FileSizeBase::NATIVE.factor();

/// Host-native file size with one decimal below 100 (e.g. `10.0 MB`, `240 KB`).
pub fn format_file_size(bytes: u64) -> String {
    format_file_size_with_base(bytes, FileSizeBase::NATIVE)
}

/// File size with one decimal below 100 in `base`.
pub fn format_file_size_with_base(bytes: u64, base: FileSizeBase) -> String {
    format_with_base(bytes, base, false)
}

/// Compact host-native file size that drops a trailing `.0` below 100
/// (e.g. `10 MB`, `21 KB`, `1.2 MB`).
pub fn format_file_size_compact(bytes: u64) -> String {
    format_file_size_compact_with_base(bytes, FileSizeBase::NATIVE)
}

/// Compact file size that drops a trailing `.0` below 100 in `base`.
pub fn format_file_size_compact_with_base(bytes: u64, base: FileSizeBase) -> String {
    format_with_base(bytes, base, true)
}

/// Host-native update download size (sub-KB values format as `0.x KB`).
pub fn format_update_size(bytes: u64) -> String {
    format_update_size_with_base(bytes, FileSizeBase::NATIVE)
}

/// Update download size in `base` (sub-KB values format as `0.x KB`).
pub fn format_update_size_with_base(bytes: u64, base: FileSizeBase) -> String {
    let factor = base.factor();
    if bytes == 0 {
        return "0 KB".into();
    }
    if bytes < factor {
        return format!("{} KB", to_fixed(bytes as f64 / factor as f64, 1));
    }
    format_file_size_with_base(bytes, base)
}

fn format_with_base(bytes: u64, base: FileSizeBase, trim_whole_decimal: bool) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    if bytes == 0 {
        return "0 B".into();
    }
    let factor = base.factor() as f64;
    // Values within 0.5 of the next unit (999.5 in decimal, 1023.5 in binary)
    // would round to "1000" / "1024" in the smaller unit.
    let threshold = factor - 0.5;
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= threshold && unit < UNITS.len() - 1 {
        value /= factor;
        unit += 1;
    }
    if unit == 0 {
        return format!("{bytes} B");
    }
    let precision = if value >= 99.95 { 0 } else { 1 };
    let formatted = to_fixed(value, precision);
    let number = if trim_whole_decimal {
        formatted.strip_suffix(".0").unwrap_or(&formatted)
    } else {
        &formatted
    };
    format!("{number} {}", UNITS[unit])
}

/// JavaScript `Number.prototype.toFixed` for small positive values: rounds the
/// exact binary value half up, where Rust formatting rounds ties to even.
fn to_fixed(value: f64, precision: usize) -> String {
    let exact = format!("{value:.40}");
    let (whole, fraction) = exact.split_once('.').unwrap_or((&exact, ""));
    let digits = fraction.as_bytes();
    let mut scaled: u64 = whole.parse().unwrap_or(0);
    for index in 0..precision {
        scaled = scaled * 10 + u64::from(digits.get(index).map_or(0, |d| d - b'0'));
    }
    if digits.get(precision).is_some_and(|digit| *digit >= b'5') {
        scaled += 1;
    }
    if precision == 0 {
        return scaled.to_string();
    }
    let divisor = 10_u64.pow(precision as u32);
    format!(
        "{}.{:0precision$}",
        scaled / divisor,
        scaled % divisor,
        precision = precision
    )
}

/// File-size units of the Maximum file size field (`KB`, `MB`, `GB`), using
/// the host file-manager base (`1,024` on Windows, `1,000` on macOS/Linux).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileSizeUnit {
    Kb,
    #[default]
    Mb,
    Gb,
}

impl FileSizeUnit {
    pub const ALL: [Self; 3] = [Self::Kb, Self::Mb, Self::Gb];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Kb => "KB",
            Self::Mb => "MB",
            Self::Gb => "GB",
        }
    }

    pub const fn factor(self) -> u64 {
        self.factor_with_base(FileSizeBase::NATIVE)
    }

    pub const fn factor_with_base(self, base: FileSizeBase) -> u64 {
        let step = base.factor();
        match self {
            Self::Kb => step,
            Self::Mb => step * step,
            Self::Gb => step * step * step,
        }
    }

    /// The maximum decimal places needed for `value_with_base` to round-trip
    /// any byte count through `bytes_with_base` without loss.
    const fn max_round_trip_precision(self, base: FileSizeBase) -> u32 {
        match (self, base) {
            (Self::Kb, FileSizeBase::Decimal) => 3,
            (Self::Mb, FileSizeBase::Decimal) => 6,
            (Self::Gb, FileSizeBase::Decimal) => 9,
            (Self::Kb, FileSizeBase::Binary) => 4,
            (Self::Mb, FileSizeBase::Binary) => 7,
            (Self::Gb, FileSizeBase::Binary) => 10,
        }
    }

    /// The screenshot field's stepper increment in this unit.
    pub const fn step(self) -> f64 {
        match self {
            Self::Kb => 1.,
            Self::Mb => 0.01,
            Self::Gb => 0.000_01,
        }
    }

    /// The screenshot field's minimum in this unit (10 KB equivalent).
    pub const fn minimum(self) -> f64 {
        match self {
            Self::Kb => 10.,
            Self::Mb => 0.01,
            Self::Gb => 0.000_01,
        }
    }

    /// Whole bytes for decimal `text` in this unit using the host base,
    /// floored without floating-point rounding; `None` for anything but digits
    /// and at most one dot.
    pub fn bytes(self, text: &str) -> Option<u64> {
        self.bytes_with_base(text, FileSizeBase::NATIVE)
    }

    /// Whole bytes for decimal `text` in this unit using `base`, floored
    /// exactly without floating-point rounding.
    pub fn bytes_with_base(self, text: &str, base: FileSizeBase) -> Option<u64> {
        let value = text.trim();
        let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
        if whole.is_empty() && fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|c| c.is_ascii_digit())
        {
            return None;
        }
        let whole = if whole.is_empty() {
            0
        } else {
            whole.parse::<u64>().ok()?
        };
        let factor = self.factor_with_base(base);
        let whole_bytes = whole.checked_mul(factor)?;
        // Exact arbitrary-precision floor of `(0.<fraction>) * factor` via
        // right-to-left base-10 carry: `rem` stays `< factor` throughout.
        let mut frac_bytes = 0_u64;
        for &digit in fraction.as_bytes().iter().rev() {
            frac_bytes = (u64::from(digit - b'0') * factor + frac_bytes) / 10;
        }
        whole_bytes.checked_add(frac_bytes)
    }

    /// `bytes` written in this unit using the host base without trailing zeros
    /// ("10", "0.25"), preserving an exact byte round-trip through [`Self::bytes`].
    pub fn value(self, bytes: u64) -> String {
        self.value_with_base(bytes, FileSizeBase::NATIVE)
    }

    /// Shortest decimal representation of `bytes` in this unit using `base`
    /// that round-trips back to `bytes` via [`Self::bytes_with_base`].
    pub fn value_with_base(self, bytes: u64, base: FileSizeBase) -> String {
        let factor = u128::from(self.factor_with_base(base));
        let bytes = u128::from(bytes);
        let max_precision = self.max_round_trip_precision(base);
        for precision in 0..=max_precision {
            let scale = 10_u128.pow(precision);
            let scaled = (bytes * scale).div_ceil(factor);
            if (scaled * factor) / scale == bytes {
                if precision == 0 {
                    return scaled.to_string();
                }
                let whole = scaled / scale;
                let fraction = scaled % scale;
                return format!("{whole}.{fraction:0width$}", width = precision as usize);
            }
        }
        unreachable!("10^max_round_trip_precision >= factor guarantees an exact match")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_formatting_matches_finder_and_shipping_rounding() {
        for (bytes, label, compact) in [
            (0, "0 B", "0 B"),
            (999, "999 B", "999 B"),
            (1_000, "1.0 KB", "1 KB"),
            (1_250, "1.3 KB", "1.3 KB"),
            (12_345, "12.3 KB", "12.3 KB"),
            (20_960, "21.0 KB", "21 KB"),
            (21_060, "21.1 KB", "21.1 KB"),
            (99_950, "100 KB", "100 KB"),
            (100_500, "101 KB", "101 KB"),
            (245_760, "246 KB", "246 KB"),
            (999_400, "999 KB", "999 KB"),
            (999_600, "1.0 MB", "1 MB"),
            (3_921_674, "3.9 MB", "3.9 MB"),
            (10_000_000, "10.0 MB", "10 MB"),
            (123_456_789_012, "123 GB", "123 GB"),
            (5_000_000_000_000, "5000 GB", "5000 GB"),
        ] {
            assert_eq!(
                format_file_size_with_base(bytes, FileSizeBase::Decimal),
                label,
                "decimal {bytes}"
            );
            assert_eq!(
                format_file_size_compact_with_base(bytes, FileSizeBase::Decimal),
                compact,
                "decimal compact {bytes}"
            );
        }
    }

    #[test]
    fn binary_formatting_matches_windows_explorer_units() {
        for (bytes, label, compact) in [
            (0, "0 B", "0 B"),
            (999, "999 B", "999 B"),
            (1_023, "1023 B", "1023 B"),
            (1_024, "1.0 KB", "1 KB"),
            (1_280, "1.3 KB", "1.3 KB"),
            (21_504, "21.0 KB", "21 KB"),
            (102_349, "100 KB", "100 KB"),
            (102_400, "100 KB", "100 KB"),
            (245_760, "240 KB", "240 KB"),
            (842_000, "822 KB", "822 KB"),
            (1_047_552, "1023 KB", "1023 KB"),
            (1_048_064, "1.0 MB", "1 MB"),
            (1_048_576, "1.0 MB", "1 MB"),
            // Matches Windows Explorer's 3.74 MB instead of decimal's 3.9 MB.
            (3_921_674, "3.7 MB", "3.7 MB"),
            (10_485_760, "10.0 MB", "10 MB"),
            (104_857_600, "100 MB", "100 MB"),
            (1_073_741_824, "1.0 GB", "1 GB"),
        ] {
            assert_eq!(
                format_file_size_with_base(bytes, FileSizeBase::Binary),
                label,
                "binary {bytes}"
            );
            assert_eq!(
                format_file_size_compact_with_base(bytes, FileSizeBase::Binary),
                compact,
                "binary compact {bytes}"
            );
        }
    }

    #[test]
    fn update_sizes_format_sub_kb_in_both_bases() {
        assert_eq!(
            format_update_size_with_base(0, FileSizeBase::Decimal),
            "0 KB"
        );
        assert_eq!(
            format_update_size_with_base(512, FileSizeBase::Decimal),
            "0.5 KB"
        );
        assert_eq!(
            format_update_size_with_base(999_600, FileSizeBase::Decimal),
            "1.0 MB"
        );
        assert_eq!(
            format_update_size_with_base(0, FileSizeBase::Binary),
            "0 KB"
        );
        assert_eq!(
            format_update_size_with_base(512, FileSizeBase::Binary),
            "0.5 KB"
        );
        assert_eq!(
            format_update_size_with_base(1_024, FileSizeBase::Binary),
            "1.0 KB"
        );
        assert_eq!(
            format_update_size_with_base(1_048_064, FileSizeBase::Binary),
            "1.0 MB"
        );
        assert_eq!(
            format_update_size_with_base(7_340_032, FileSizeBase::Binary),
            "7.0 MB"
        );
        assert_eq!(
            format_update_size_with_base(12_582_912, FileSizeBase::Binary),
            "12.0 MB"
        );
    }

    #[test]
    fn file_size_units_parse_floor_and_round_trip_in_both_bases() {
        // Decimal base
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base("10", FileSizeBase::Decimal),
            Some(10_000_000)
        );
        assert_eq!(
            FileSizeUnit::Kb.bytes_with_base("100.0199", FileSizeBase::Decimal),
            Some(100_019)
        );
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base(".1000199", FileSizeBase::Decimal),
            Some(100_019)
        );
        assert_eq!(
            FileSizeUnit::Gb.bytes_with_base("0.0001000199", FileSizeBase::Decimal),
            Some(100_019)
        );
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base("0.099999999", FileSizeBase::Decimal),
            Some(99_999)
        );
        assert_eq!(
            FileSizeUnit::Kb.bytes_with_base("18446744073709551.615", FileSizeBase::Decimal),
            Some(u64::MAX)
        );
        assert_eq!(
            FileSizeUnit::Kb.bytes_with_base("18446744073709551.616", FileSizeBase::Decimal),
            None
        );
        assert_eq!(
            FileSizeUnit::Mb.value_with_base(10_000_000, FileSizeBase::Decimal),
            "10"
        );
        assert_eq!(
            FileSizeUnit::Kb.value_with_base(1_500_000, FileSizeBase::Decimal),
            "1500"
        );

        // Binary base
        assert_eq!(
            FileSizeUnit::Kb.bytes_with_base("100", FileSizeBase::Binary),
            Some(102_400)
        );
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base("10", FileSizeBase::Binary),
            Some(10_485_760)
        );
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base("1.5", FileSizeBase::Binary),
            Some(1_572_864)
        );
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base(".1", FileSizeBase::Binary),
            Some(104_857)
        );
        assert_eq!(
            FileSizeUnit::Mb.bytes_with_base("3.74", FileSizeBase::Binary),
            Some(3_921_674)
        );
        assert_eq!(
            FileSizeUnit::Gb.bytes_with_base("1", FileSizeBase::Binary),
            Some(1_073_741_824)
        );
        assert_eq!(
            FileSizeUnit::Gb
                .bytes_with_base("0.000000000931322574615478515625", FileSizeBase::Binary),
            Some(1)
        );
        assert_eq!(
            FileSizeUnit::Mb.value_with_base(10_485_760, FileSizeBase::Binary),
            "10"
        );
        assert_eq!(
            FileSizeUnit::Kb.value_with_base(10_485_760, FileSizeBase::Binary),
            "10240"
        );
        assert_eq!(
            FileSizeUnit::Kb.value_with_base(1_572_864, FileSizeBase::Binary),
            "1536"
        );
        assert_eq!(
            FileSizeUnit::Mb.value_with_base(1_572_864, FileSizeBase::Binary),
            "1.5"
        );
        assert_eq!(
            FileSizeUnit::Mb.value_with_base(3_921_674, FileSizeBase::Binary),
            "3.74"
        );
        // Verify exact Windows recording/editor/update host test vectors.
        assert_eq!(
            FileSizeUnit::Gb.value_with_base(129_499_136, FileSizeBase::Binary),
            "0.120605469"
        );
        assert_eq!(
            FileSizeUnit::Gb.value_with_base(102_400, FileSizeBase::Binary),
            "0.000095368"
        );
        assert_eq!(
            FileSizeUnit::Mb.value_with_base(51_200, FileSizeBase::Binary),
            "0.048829"
        );
        assert_eq!(
            format_update_size_with_base(104_000_000, FileSizeBase::Binary),
            "99.2 MB"
        );
        assert_eq!(
            format_update_size_with_base(52_000_000, FileSizeBase::Binary),
            "49.6 MB"
        );
        assert_eq!(
            format_update_size_with_base(1_000, FileSizeBase::Binary),
            "1.0 KB"
        );

        // Invalid strings fail in both bases.
        for base in [FileSizeBase::Decimal, FileSizeBase::Binary] {
            for invalid in ["", ".", "-1", "NaN", "inf", "1.2.3", "1x", "1e3", "０.1"] {
                assert_eq!(
                    FileSizeUnit::Kb.bytes_with_base(invalid, base),
                    None,
                    "{invalid}"
                );
            }
            for unit in FileSizeUnit::ALL {
                for bytes in [
                    0,
                    1,
                    99_999,
                    100_000,
                    100_019,
                    102_400,
                    3_921_674,
                    10_123_456,
                    10_485_760,
                    u64::MAX,
                ] {
                    let text = unit.value_with_base(bytes, base);
                    assert_eq!(
                        unit.bytes_with_base(&text, base),
                        Some(bytes),
                        "{base:?} {unit:?} {bytes} -> {text:?}"
                    );
                }
            }
        }
    }
}
