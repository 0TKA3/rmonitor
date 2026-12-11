mod app;
mod cli;
mod collect;
mod format;
mod render;
mod watch;

use std::io::{self, ErrorKind, IsTerminal, Write};

use anyhow::Result;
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

/// Run the monitor using command-line arguments.
///
/// Shared by the `rmonitor`, `rmon` and `rmoni` binaries.
pub fn run() -> Result<()> {
    let cli = cli::Cli::parse();
    let stdout_is_tty = std::io::stdout().is_terminal();
    let color = !cli.no_color && stdout_is_tty;

    if cli.one_shot() {
        snapshot(&cli, color, stdout_is_tty)
    } else {
        watch::run(cli.interval, cli.top as usize, color, cli.ascii)
    }
}

fn snapshot(cli: &cli::Cli, color: bool, stdout_is_tty: bool) -> Result<()> {
    let mut collector = collect::Collector::new(cli.top as usize);
    let snapshot = collector.snapshot();

    if cli.json {
        let json = serde_json::to_string_pretty(&snapshot)?;
        write_stdout(&format!("{json}\n"))
    } else {
        let width = if stdout_is_tty { terminal_size().0 } else { 80 };
        let renderer = render::Renderer::new(color, width, usize::MAX).ascii(cli.ascii);
        write_stdout(&renderer.render(&snapshot, None))
    }
}
