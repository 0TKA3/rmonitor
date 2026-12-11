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
    let color = use_color(cli.no_color, stdout_is_tty);

    if cli.one_shot() {
        snapshot(&cli, color, stdout_is_tty)
    } else {
        watch::run(cli.interval, cli.top as usize, color, cli.ascii)
    }
}

/// Standard color policy: the command-line flag wins, then `NO_COLOR`, then
/// `CLICOLOR_FORCE`/`CLICOLOR`, and finally the terminal itself.
fn use_color(no_color_flag: bool, stdout_is_tty: bool) -> bool {
    let env = ColorEnv {
        no_color: anstyle_query::no_color(),
        clicolor: anstyle_query::clicolor(),
        clicolor_force: anstyle_query::clicolor_force(),
        term_supports: anstyle_query::term_supports_color(),
    };
    color_enabled(no_color_flag, stdout_is_tty, env)
}

struct ColorEnv {
    no_color: bool,
    clicolor: Option<bool>,
    clicolor_force: bool,
    term_supports: bool,
}

fn color_enabled(no_color_flag: bool, stdout_is_tty: bool, env: ColorEnv) -> bool {
    if no_color_flag || env.no_color {
        return false;
    }
    if env.clicolor_force {
        return true;
    }
    if env.clicolor == Some(false) {
        return false;
    }
    stdout_is_tty && env.term_supports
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

#[cfg(test)]
mod tests {
    use super::*;

    fn env(no_color: bool, clicolor: Option<bool>, force: bool, supports: bool) -> ColorEnv {
        ColorEnv {
            no_color,
            clicolor,
            clicolor_force: force,
            term_supports: supports,
        }
    }

    #[test]
    fn color_flag_wins_over_the_environment() {
        assert!(!color_enabled(
            true,
            true,
            env(false, Some(true), true, true)
        ));
        assert!(!color_enabled(true, true, env(false, None, false, true)));
    }

    #[test]
    fn no_color_and_clicolor_disable_colors() {
        assert!(!color_enabled(false, true, env(true, None, false, true)));
        assert!(!color_enabled(
            false,
            true,
            env(false, Some(false), false, true)
        ));
    }

    #[test]
    fn force_enables_colors_even_without_a_terminal() {
        assert!(color_enabled(false, false, env(false, None, true, false)));
    }

    #[test]
    fn colors_need_a_terminal_that_supports_them() {
        assert!(color_enabled(
            false,
            true,
            env(false, Some(true), false, true)
        ));
        assert!(!color_enabled(false, false, env(false, None, false, true)));
        assert!(!color_enabled(false, true, env(false, None, false, false)));
    }
}
