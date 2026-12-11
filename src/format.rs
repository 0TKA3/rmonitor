use std::time::Duration;

use unicode_truncate::{Alignment, UnicodeTruncateStr};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

/// Format a byte count with binary units, e.g. `1.5 GiB`.
pub fn bytes(value: u64) -> String {
    if value < 1024 {
        return format!("{value} B");
    }

    // Move up a unit once the value would round to 1024 in the current one.
    let mut number = value as f64;
    let mut unit = 0;
    while number >= 1023.5 && unit < UNITS.len() - 1 {
        number /= 1024.0;
        unit += 1;
    }

    format!("{} {}", trimmed(format_scaled(number, 2)), UNITS[unit])
}

/// Format a pair of byte counts sharing one unit, e.g. `305 / 460 GiB`.
pub fn bytes_pair(used: u64, total: u64) -> String {
    let mut scale = 1.0_f64;
    let mut unit = 0;
    while total as f64 / scale >= 1023.5 && unit < UNITS.len() - 1 {
        scale *= 1024.0;
        unit += 1;
    }

    if unit == 0 {
        return format!("{used} / {total} B");
    }

    let used = trimmed(format_scaled(used as f64 / scale, 2));
    let total = trimmed(format_scaled(total as f64 / scale, 1));
    format!("{used} / {total} {}", UNITS[unit])
}

fn format_scaled(value: f64, precision: usize) -> String {
    if value >= 100.0 {
        format!("{value:.0}")
    } else if value >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.prec$}", prec = precision)
    }
}

fn trimmed(mut text: String) -> String {
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    text
}

/// Format an integer with thousands separators, e.g. `1,234,567`.
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Format a throughput value, e.g. `1.2 MiB/s`.
pub fn rate(bytes_per_second: f64) -> String {
    if !bytes_per_second.is_finite() || bytes_per_second <= 0.0 {
        return "0 B/s".to_string();
    }
    format!("{}/s", bytes(bytes_per_second.round() as u64))
}

/// Format a duration using its two most significant units, e.g. `3d 4h`.
pub fn duration(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;

    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// Format a refresh interval, e.g. `500ms`, `1s` or `1.5s`.
pub fn interval(value: Duration) -> String {
    let millis = value.as_millis();
    if millis < 1000 {
        return format!("{millis}ms");
    }

    let seconds = value.as_secs_f64();
    if (seconds - seconds.round()).abs() < f64::EPSILON {
        format!("{}s", seconds.round() as u64)
    } else {
        format!("{seconds:.1}s")
    }
}

/// Replace control characters (escape sequences, newlines, tabs) so that text
/// taken from the system cannot change the terminal's state or break the layout.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

/// Terminal columns used by a character. Combining marks and other zero-width
/// characters take none; wide CJK characters and emoji take two.
pub fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

/// Terminal columns used by `text`.
pub fn text_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncate to `max_cols` terminal columns, appending an ellipsis when cut.
/// The cut never lands inside a grapheme cluster.
pub fn truncate(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if text_width(text) <= max_cols {
        return text.to_string();
    }
    if max_cols == 1 {
        return "…".to_string();
    }

    let (start, _) = text.unicode_truncate(max_cols - 1);
    format!("{start}…")
}

/// Pad `text` to `cols` terminal columns on the right.
pub fn pad_left(text: &str, cols: usize) -> String {
    text.unicode_pad(cols, Alignment::Left, false).into_owned()
}

/// Pad `text` to `cols` terminal columns on the left.
pub fn pad_right(text: &str, cols: usize) -> String {
    text.unicode_pad(cols, Alignment::Right, false).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1 KiB");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(9 * 1024 * 1024 * 1024), "9 GiB");
        assert_eq!(bytes(16 * 1024 * 1024 * 1024), "16 GiB");
        assert_eq!(bytes(250 * 1024 * 1024), "250 MiB");
        assert_eq!(bytes(1023 * 1024), "1023 KiB");
        assert_eq!(bytes(1024 * 1024 - 1), "1 MiB");
    }

    #[test]
    fn formats_counts() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1_000), "1,000");
        assert_eq!(count(1_234_567), "1,234,567");
    }

    #[test]
    fn formats_byte_pairs() {
        assert_eq!(bytes_pair(0, 0), "0 / 0 B");
        assert_eq!(
            bytes_pair(541 * 1024 * 1024, 544 * 1024 * 1024),
            "541 / 544 MiB"
        );
        assert_eq!(
            bytes_pair(305 * 1024 * 1024 * 1024, 460 * 1024 * 1024 * 1024),
            "305 / 460 GiB"
        );
        assert_eq!(
            bytes_pair(669 * 1024 * 1024, 2 * 1024 * 1024 * 1024),
            "0.65 / 2 GiB"
        );
    }

    #[test]
    fn formats_rates() {
        assert_eq!(rate(0.0), "0 B/s");
        assert_eq!(rate(-10.0), "0 B/s");
        assert_eq!(rate(1024.0), "1 KiB/s");
        assert_eq!(rate(1536.0), "1.5 KiB/s");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(45), "45s");
        assert_eq!(duration(3_661), "1h 1m");
        assert_eq!(duration(90_061), "1d 1h");
    }

    #[test]
    fn formats_intervals() {
        assert_eq!(interval(Duration::from_millis(500)), "500ms");
        assert_eq!(interval(Duration::from_secs(1)), "1s");
        assert_eq!(interval(Duration::from_millis(1500)), "1.5s");
    }

    #[test]
    fn measures_wide_characters() {
        assert_eq!(text_width("abc"), 3);
        assert_eq!(text_width("日本"), 4);
        assert_eq!(truncate("日本語テキスト", 5), "日本…");
    }

    #[test]
    fn combining_marks_take_no_columns() {
        assert_eq!(text_width("e\u{301}"), 1);
        assert_eq!(char_width('\u{301}'), 0);
        assert_eq!(truncate("e\u{301}clair", 2), "e\u{301}…");
    }

    #[test]
    fn pads_by_display_columns() {
        assert_eq!(pad_left("ab", 4), "ab  ");
        assert_eq!(pad_right("ab", 4), "  ab");
        assert_eq!(text_width(&pad_left("日本", 5)), 5);
        assert_eq!(text_width(&pad_right("ab", 5)), 5);
    }

    #[test]
    fn sanitizes_control_characters() {
        assert_eq!(sanitize("plain name"), "plain name");
        assert_eq!(sanitize("evil\x1b[31mred"), "evil?[31mred");
        assert_eq!(sanitize("two\nlines\tand tab"), "two?lines?and tab");
    }

    #[test]
    fn truncates_text() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello", 5), "hello");
        assert_eq!(truncate("hello world", 8), "hello w…");
        assert_eq!(truncate("hello", 1), "…");
        assert_eq!(truncate("hello", 0), "");
        assert_eq!(truncate("héllo wörld", 6), "héllo…");
    }
}
