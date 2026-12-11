use std::time::Duration;

use clap::{Parser, Subcommand};

/// A small, fast system monitor for the terminal.
///
/// `rmonitor` prints a single snapshot by default and can redraw it
/// continuously in watch mode. Use `--json` for machine-readable output.
#[derive(Debug, Parser)]
#[command(
    name = "rmonitor",
    version,
    about = "A small, fast system monitor for the terminal",
    disable_help_subcommand = true,
    max_term_width = 100
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Refresh interval for `watch` (e.g. 100ms, 1s, 2.5)
    #[arg(
        short,
        long,
        global = true,
        default_value = "1s",
        value_name = "DURATION",
        value_parser = parse_interval
    )]
    pub interval: Duration,

    /// Number of processes to list
    #[arg(
        short = 'n',
        long,
        global = true,
        default_value_t = 5,
        value_name = "N",
        value_parser = clap::value_parser!(u64).range(1..=50)
    )]
    pub top: u64,

    /// Print one snapshot as JSON
    #[arg(long, global = true)]
    pub json: bool,

    /// Disable ANSI colors
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum Command {
    /// Print one snapshot and exit (default)
    Snapshot,
    /// Redraw the snapshot continuously until `q` is pressed
    Watch,
}

/// Parse an interval such as `500ms`, `2s` or a bare number of seconds.
pub fn parse_interval(raw: &str) -> Result<Duration, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("interval must not be empty".to_string());
    }

    let (number, scale_ms) = if let Some(rest) = raw.strip_suffix("ms") {
        (rest, 1.0)
    } else if let Some(rest) = raw.strip_suffix('s') {
        (rest, 1000.0)
    } else {
        (raw, 1000.0)
    };

    let value: f64 = number
        .trim()
        .parse()
        .map_err(|_| format!("`{raw}` is not a valid interval; try `500ms`, `1s` or `2`"))?;

    if !value.is_finite() || value <= 0.0 {
        return Err(format!("interval `{raw}` must be greater than zero"));
    }

    let millis = value * scale_ms;
    if !(100.0..=3_600_000.0).contains(&millis) {
        return Err("interval must be between 100ms and 1h".to_string());
    }

    Ok(Duration::from_secs_f64(millis / 1000.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_intervals() {
        assert_eq!(parse_interval("1s").unwrap(), Duration::from_secs(1));
        assert_eq!(parse_interval("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_interval("0.5").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_interval(" 2 ").unwrap(), Duration::from_secs(2));
        assert_eq!(parse_interval("1.5s").unwrap(), Duration::from_millis(1500));
    }

    #[test]
    fn rejects_bad_intervals() {
        assert!(parse_interval("").is_err());
        assert!(parse_interval("fast").is_err());
        assert!(parse_interval("0s").is_err());
        assert!(parse_interval("-1s").is_err());
        assert!(parse_interval("50ms").is_err());
        assert!(parse_interval("2h").is_err());
    }
}
