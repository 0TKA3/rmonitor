use std::time::Duration;

use clap::Parser;
use sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;

/// A small, fast system monitor for the terminal.
///
/// `rmonitor` starts a live view and refreshes it every second. Use
/// `--snapshot` for a one-off report or `--json` for machine-readable output.
#[derive(Debug, Parser)]
#[command(
    name = "rmonitor",
    version,
    about = "A small, fast system monitor for the terminal",
    max_term_width = 100
)]
pub struct Cli {
    /// Refresh interval in watch mode (e.g. 200ms, 1s, 2.5)
    #[arg(
        short,
        long,
        default_value = "1s",
        value_name = "DURATION",
        value_parser = parse_interval
    )]
    pub interval: Duration,

    /// Number of processes shown in the overview and JSON
    #[arg(
        short = 'n',
        long,
        default_value_t = 5,
        value_name = "N",
        value_parser = clap::value_parser!(u64).range(1..=50)
    )]
    pub top: u64,

    /// Print a single snapshot and exit instead of watching
    #[arg(short = 's', long)]
    pub snapshot: bool,

    /// Print one snapshot as JSON (implies --snapshot)
    #[arg(long)]
    pub json: bool,

    /// Disable ANSI colors
    #[arg(long)]
    pub no_color: bool,

    /// Use plain ASCII instead of Unicode symbols for bars and separators
    #[arg(long)]
    pub ascii: bool,
}

impl Cli {
    /// `--json` is inherently a one-off, so it implies `--snapshot`.
    pub fn one_shot(&self) -> bool {
        self.snapshot || self.json
    }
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

    // CPU usage is a delta between samples, so faster refreshes would only
    // repeat the previous numbers.
    let min_millis = MINIMUM_CPU_UPDATE_INTERVAL.as_millis() as f64;
    let millis = value * scale_ms;
    if !(min_millis..=3_600_000.0).contains(&millis) {
        return Err(format!(
            "interval must be between {}ms and 1h",
            MINIMUM_CPU_UPDATE_INTERVAL.as_millis()
        ));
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
        assert!(parse_interval("150ms").is_err());
        assert!(parse_interval("2h").is_err());
    }

    #[test]
    fn watch_is_the_default() {
        let cli = Cli::try_parse_from(["rmonitor"]).unwrap();
        assert!(!cli.one_shot());
        assert_eq!(cli.interval, Duration::from_secs(1));
    }

    #[test]
    fn ascii_is_opt_in() {
        assert!(Cli::try_parse_from(["rmonitor", "--ascii"]).unwrap().ascii);
        assert!(!Cli::try_parse_from(["rmonitor"]).unwrap().ascii);
    }

    #[test]
    fn snapshot_and_json_are_one_shot() {
        let snapshot = Cli::try_parse_from(["rmonitor", "--snapshot"]).unwrap();
        assert!(snapshot.one_shot());

        let json = Cli::try_parse_from(["rmonitor", "--json"]).unwrap();
        assert!(json.one_shot());
    }
}
