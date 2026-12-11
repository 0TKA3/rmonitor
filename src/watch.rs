use std::io::{ErrorKind, IsTerminal, Write};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute, queue};

use crate::collect::Collector;
use crate::format;
use crate::render::Renderer;
use crate::terminal_size;

/// Restores the terminal if watch mode exits early or panics.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen, cursor::Show);
    }
}

pub fn run(interval: Duration, top: usize, color: bool) -> Result<()> {
    let mut collector = Collector::new(top);

    // When output is piped, behave like a plain repeating snapshot stream.
    if !std::io::stdout().is_terminal() {
        let renderer = Renderer::new(false, 100, usize::MAX);
        let mut out = std::io::stdout();
        loop {
            let snapshot = collector.snapshot();
            let frame = format!("{}\n", renderer.render(&snapshot, None));
            if let Err(err) = out.write_all(frame.as_bytes()).and_then(|()| out.flush()) {
                if err.kind() == ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(err.into());
            }
            std::thread::sleep(interval);
        }
    }

    terminal::enable_raw_mode()?;
    let _guard = TerminalGuard;
    let mut out = std::io::stdout().lock();
    execute!(out, EnterAlternateScreen, cursor::Hide)?;

    loop {
        let (width, height) = terminal_size();
        let renderer = Renderer::new(color, width, height);
        let snapshot = collector.snapshot();
        let hint = format!("q quit · r refresh · every {}", format::interval(interval));
        let frame = renderer.render(&snapshot, Some(&hint));

        draw(&mut out, &frame, height)?;

        if !wait_for_input(interval)? {
            return Ok(());
        }
    }
}

/// Redraw in place: overwrite each line and clear anything left over from the
/// previous, possibly taller, frame.
fn draw(out: &mut impl Write, frame: &str, height: usize) -> Result<()> {
    let lines = frame
        .trim_end_matches('\n')
        .split('\n')
        .take(height)
        .collect::<Vec<_>>();

    queue!(out, cursor::MoveTo(0, 0))?;
    for (index, line) in lines.iter().enumerate() {
        write!(out, "{line}")?;
        queue!(out, Clear(ClearType::UntilNewLine))?;
        if index + 1 < lines.len() {
            write!(out, "\r\n")?;
        }
    }
    queue!(out, Clear(ClearType::FromCursorDown))?;
    out.flush()?;
    Ok(())
}

/// Wait until the refresh interval elapses. Returns `false` when the user
/// asked to quit.
fn wait_for_input(interval: Duration) -> Result<bool> {
    let deadline = Instant::now() + interval;

    loop {
        let now = Instant::now();
        if now >= deadline {
            return Ok(true);
        }

        if event::poll(deadline - now)? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if is_quit(&key) {
                        return Ok(false);
                    }
                    if key.code == KeyCode::Char('r') {
                        return Ok(true);
                    }
                }
                Event::Resize(_, _) => return Ok(true),
                _ => {}
            }
        }
    }
}

fn is_quit(key: &KeyEvent) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return true;
    }
    matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
}
