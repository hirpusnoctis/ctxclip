//! Human-friendly byte-size parsing.
//!
//! ctxclip exposes a few size-related options such as `--max-file-size` and
//! `--converted-max-size`. Users should be able to pass values that feel natural
//! in a CLI without pulling in a full units/parsing dependency.
//!
//! Supported inputs:
//!
//! - `1024`
//! - `1024b`
//! - `256kb`
//! - `1mb`
//! - `1gb`
//!
//! Suffixes are case-insensitive, and whitespace between the number and suffix
//! is ignored, so `256 KB` and `256kb` are equivalent.
//!
//! Multipliers use binary units because file sizes in developer tooling are
//! generally expected to be powers of 1024.

/// Number of bytes in one kibibyte.
const KB: u64 = 1024;

/// Number of bytes in one mebibyte.
const MB: u64 = KB * 1024;

/// Number of bytes in one gibibyte.
const GB: u64 = MB * 1024;

/// Parse a human-friendly size string into bytes.
///
/// The parser intentionally accepts only whole numbers. Decimal inputs such as
/// `1.5mb` are rejected to keep behavior simple and unambiguous.
pub fn parse_size(input: &str) -> Result<u64, String> {
    let compact = compact_size_input(input)?;

    let split_at =
        first_non_digit_index(&compact).ok_or_else(|| format!("invalid size `{input}`"))?;

    let (number, suffix) = compact.split_at(split_at);
    let amount = parse_amount(number, input)?;
    let multiplier = parse_suffix_multiplier(suffix)?;

    amount
        .checked_mul(multiplier)
        .ok_or_else(|| format!("size `{input}` is too large"))
}

/// Format bytes for user-facing summaries.
///
/// The formatter keeps output intentionally compact:
///
/// - exact GiB values become `N GB`;
/// - exact MiB values become `N MB`;
/// - exact KiB values become `N KB`;
/// - everything else stays in bytes.
///
/// This avoids pretending to have precision that the display does not actually
/// need.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= GB && bytes % GB == 0 {
        format!("{} GB", bytes / GB)
    } else if bytes >= MB && bytes % MB == 0 {
        format!("{} MB", bytes / MB)
    } else if bytes >= KB && bytes % KB == 0 {
        format!("{} KB", bytes / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Remove whitespace and validate that the input is not empty.
fn compact_size_input(input: &str) -> Result<String, String> {
    let compact: String = input.chars().filter(|ch| !ch.is_whitespace()).collect();

    if compact.is_empty() {
        Err("size cannot be empty".to_string())
    } else {
        Ok(compact)
    }
}

/// Return the index where the numeric prefix ends.
///
/// The returned index is also the start of the suffix. `None` means the value
/// does not start with a digit.
fn first_non_digit_index(value: &str) -> Option<usize> {
    let digit_count = value.chars().take_while(|ch| ch.is_ascii_digit()).count();

    if digit_count == 0 {
        None
    } else {
        Some(digit_count)
    }
}

/// Parse the numeric prefix.
fn parse_amount(number: &str, original_input: &str) -> Result<u64, String> {
    number
        .parse()
        .map_err(|_| format!("invalid size `{original_input}`"))
}

/// Parse the optional size suffix.
fn parse_suffix_multiplier(suffix: &str) -> Result<u64, String> {
    match suffix.to_ascii_lowercase().as_str() {
        "" | "b" => Ok(1),
        "kb" => Ok(KB),
        "mb" => Ok(MB),
        "gb" => Ok(GB),
        _ => Err(format!(
            "invalid size suffix `{suffix}`; expected b, kb, mb, or gb"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_bytes() {
        assert_eq!(parse_size("1024").unwrap(), 1024);
        assert_eq!(parse_size("1024b").unwrap(), 1024);
        assert_eq!(parse_size("1024 B").unwrap(), 1024);
    }

    #[test]
    fn parses_suffixes_case_insensitively() {
        assert_eq!(parse_size("256kb").unwrap(), 256 * KB);
        assert_eq!(parse_size("1MB").unwrap(), MB);
        assert_eq!(parse_size("2 GB").unwrap(), 2 * GB);
    }

    #[test]
    fn rejects_invalid_sizes() {
        assert!(parse_size("").is_err());
        assert!(parse_size("abc").is_err());
        assert!(parse_size("1.5mb").is_err());
        assert!(parse_size("-1").is_err());
    }

    #[test]
    fn rejects_unknown_suffixes() {
        assert!(parse_size("12tb").is_err());
        assert!(parse_size("12kib").is_err());
    }

    #[test]
    fn rejects_overflowing_sizes() {
        assert!(parse_size("18446744073709551615gb").is_err());
    }

    #[test]
    fn formats_exact_units() {
        assert_eq!(format_bytes(1), "1 B");
        assert_eq!(format_bytes(KB), "1 KB");
        assert_eq!(format_bytes(2 * MB), "2 MB");
        assert_eq!(format_bytes(3 * GB), "3 GB");
    }

    #[test]
    fn formats_non_exact_units_as_bytes() {
        assert_eq!(format_bytes(KB + 1), "1025 B");
        assert_eq!(format_bytes(MB + 512), "1049088 B");
    }
}
