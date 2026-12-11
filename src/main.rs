mod cli;
mod collect;
mod format;
mod render;
mod watch;

use std::io::{self, ErrorKind, IsTerminal, Write};

use anyhow::{Result, bail};
use clap::Parser;

/// Terminal size in columns and rows, falling back to 80x24.
pub(crate) fn terminal_size() -> (usize, usize) {
    crossterm::terminal::size()
        .ok()
        .map(|(width, height)| (width as usize, height as usize))
        .filter(|(width, height)| *width > 0 && *height > 0)
        .unwrap_or((80, 24))
}

/// Write to stdout, treating a closed pipe (e.g. `rmonitor | head`) as success.
fn write_stdout(text: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn main() -> Result<()> {
    let cli = cli::Cli::parse();
    let stdout_is_tty = std::io::stdout().is_terminal();

    match cli.command.unwrap_or(cli::Command::Snapshot) {
        cli::Command::Snapshot => {
            let mut collector = collect::Collector::new(cli.top as usize);
            let snapshot = collector.snapshot();

            if cli.json {
                let json = serde_json::to_string_pretty(&snapshot)?;
                write_stdout(&format!("{json}\n"))?;
            } else {
                let width = if stdout_is_tty { terminal_size().0 } else { 80 };
                let renderer =
                    render::Renderer::new(!cli.no_color && stdout_is_tty, width, usize::MAX);
                write_stdout(&renderer.render(&snapshot, None))?;
            }
        }
        cli::Command::Watch => {
            if cli.json {
                bail!(
                    "`--json` is not supported with `watch`; \
                     run `rmonitor --json` for a one-off snapshot"
                );
            }
            let color = !cli.no_color && stdout_is_tty;
            watch::run(cli.interval, cli.top as usize, color)?;
        }
    }

    Ok(())
}
