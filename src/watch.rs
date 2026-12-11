use std::io::{ErrorKind, IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, execute, queue};
use signal_hook::consts::SIGTERM;

use crate::app::{App, Tab as AppTab};
use crate::collect::{Collector, ProcessInfo, Snapshot};
use crate::format;
use crate::render::Renderer;
use crate::terminal_size;

/// Longest single wait for input. Bounds how long a termination signal can go
/// unnoticed while the refresh deadline is far away or the view is paused.
const MAX_POLL: Duration = Duration::from_millis(200);

/// Restores the terminal if watch mode exits early or panics.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(std::io::stdout(), LeaveAlternateScreen, cursor::Show);
    }
}

enum KeyAction {
    Ignored,
    Handled,
    Refresh,
    Quit,
    KillSelf {
        pid: u32,
        start_time: u64,
        force: bool,
    },
}

pub fn run(interval: Duration, top: usize, color: bool, ascii: bool) -> Result<()> {
    let mut collector = Collector::new(top);

    // When output is piped, behave like a plain repeating snapshot stream.
    if !std::io::stdout().is_terminal() {
        let renderer = Renderer::new(false, 100, usize::MAX).ascii(ascii);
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

    // SIGTERM arrives outside the key handler; the loop checks this flag and
    // returns, so `TerminalGuard` restores the terminal. SIGHUP is left at its
    // default: the terminal is already gone, and reading a hung-up tty can keep
    // crossterm's poll from returning, so the flag would never be checked.
    let terminate = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGTERM, Arc::clone(&terminate))?;

    terminal::enable_raw_mode()?;
    let _guard = TerminalGuard;
    let mut out = std::io::stdout().lock();
    execute!(out, EnterAlternateScreen, cursor::Hide)?;

    let mut snapshot = collector.snapshot();
    let mut processes = collector.processes().to_vec();
    let mut app = App::new();
    app.current_user = collector.current_user();
    app.record(&snapshot);
    app.sync(&snapshot, &processes);
    let hint = format!("every {}", format::interval(interval));
    let mut next_refresh = Instant::now() + interval;

    loop {
        app.expire_notice(Instant::now());
        let (width, height) = terminal_size();
        let renderer = Renderer::new(color, width, height).ascii(ascii);
        let frame = renderer.render_interactive(&snapshot, &processes, &mut app, &hint);
        draw(&mut out, &frame, height)?;

        let mut refresh = false;
        let mut force_disks = false;
        loop {
            if terminate.load(Ordering::Relaxed) {
                return Ok(());
            }
            if !app.paused {
                let now = Instant::now();
                if now >= next_refresh {
                    refresh = true;
                    break;
                }
            }

            // While paused there is no refresh deadline; the loop only wakes
            // for input, a resize or the signal check so navigation stays
            // responsive.
            let wait = if app.paused {
                MAX_POLL
            } else {
                next_refresh
                    .saturating_duration_since(Instant::now())
                    .min(MAX_POLL)
            };

            if !event::poll(wait)? {
                continue;
            }

            match event::read()? {
                Event::Key(key) => {
                    match handle_key(key, &mut app, &snapshot, &processes, &mut collector) {
                        KeyAction::Quit => return Ok(()),
                        KeyAction::Refresh => {
                            refresh = true;
                            force_disks = true;
                            break;
                        }
                        KeyAction::KillSelf {
                            pid,
                            start_time,
                            force,
                        } => {
                            // Restore the terminal before signaling ourselves:
                            // a successful self-kill never returns to this loop.
                            leave_screen(&mut out);
                            let result = collector.kill_process(pid, start_time, force);
                            if result.is_ok() {
                                return Ok(());
                            }

                            // The signal failed, so bring the UI back.
                            terminal::enable_raw_mode()?;
                            execute!(out, EnterAlternateScreen, cursor::Hide)?;
                            app.finish_kill(result);
                            refresh = true;
                            break;
                        }
                        KeyAction::Handled => break,
                        KeyAction::Ignored => {}
                    }
                }
                Event::Resize(_, _) => break,
                _ => {}
            }
        }

        if refresh {
            snapshot = if force_disks {
                collector.snapshot_forced_disks()
            } else {
                collector.snapshot()
            };
            processes = collector.processes().to_vec();
            app.record(&snapshot);
            app.sync(&snapshot, &processes);
            app.refreshes += 1;
            update_detail(&mut app, &collector);
            next_refresh = Instant::now() + interval;
        }
    }
}

fn handle_key(
    key: KeyEvent,
    app: &mut App,
    snapshot: &Snapshot,
    processes: &[ProcessInfo],
    collector: &mut Collector,
) -> KeyAction {
    use KeyCode::*;

    if key.kind != KeyEventKind::Press {
        return KeyAction::Ignored;
    }
    let latin = latin_layout(key);
    if latin.modifiers.contains(KeyModifiers::CONTROL) && latin.code == Char('c') {
        return KeyAction::Quit;
    }

    if app.searching {
        return match key.code {
            Esc => {
                app.cancel_search(processes);
                KeyAction::Handled
            }
            Enter => {
                app.apply_search();
                KeyAction::Handled
            }
            Backspace => {
                app.backspace_search(processes);
                KeyAction::Handled
            }
            Tab => {
                app.apply_search();
                app.next_tab();
                KeyAction::Handled
            }
            BackTab => {
                app.apply_search();
                app.prev_tab();
                KeyAction::Handled
            }
            Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                app.push_search(ch, processes);
                KeyAction::Handled
            }
            _ => KeyAction::Ignored,
        };
    }

    // Commands match the key's position on a QWERTY keyboard, so they work in
    // any layout. Search above keeps the typed characters as they are.
    let key = latin;

    if key.code == Char('q') {
        return KeyAction::Quit;
    }

    if app.help {
        return match key.code {
            Char('?') | Esc => {
                app.help = false;
                KeyAction::Handled
            }
            _ => KeyAction::Ignored,
        };
    }

    if app.confirm_kill {
        return match key.code {
            Char('y') => perform_kill(app, collector, false),
            Char('K') => perform_kill(app, collector, true),
            Char('n') | Esc | Left => {
                app.cancel_kill();
                KeyAction::Handled
            }
            _ => KeyAction::Ignored,
        };
    }

    match key.code {
        Char('p') | Char('P') => {
            app.toggle_pause();
            KeyAction::Handled
        }
        Char('?') => {
            app.help = true;
            KeyAction::Handled
        }
        Char('r') => KeyAction::Refresh,
        Char('t') if app.tab == AppTab::Processes && !app.detail => {
            app.toggle_tree(processes);
            KeyAction::Handled
        }
        Char('u') if app.tab == AppTab::Processes && !app.detail => {
            app.toggle_mine(processes);
            KeyAction::Handled
        }
        Char('/') if app.tab == AppTab::Processes && !app.detail => {
            app.start_search();
            KeyAction::Handled
        }
        Char('s') if !app.detail && matches!(app.tab, AppTab::Overview | AppTab::Processes) => {
            app.cycle_sort(processes);
            KeyAction::Handled
        }
        Char('S') if !app.detail && matches!(app.tab, AppTab::Overview | AppTab::Processes) => {
            app.toggle_sort_direction(processes);
            KeyAction::Handled
        }
        Char('k') if app.tab == AppTab::Processes => {
            app.request_kill(processes);
            KeyAction::Handled
        }
        Tab => {
            app.next_tab();
            KeyAction::Handled
        }
        BackTab => {
            app.prev_tab();
            KeyAction::Handled
        }
        Char(ch @ '1'..='4') => {
            if let Some(tab) = AppTab::from_index(ch as usize - '1' as usize) {
                app.set_tab(tab);
            }
            KeyAction::Handled
        }
        Up | Down => {
            let step = arrow_step(key.modifiers);
            let delta = if key.code == Up { -step } else { step };
            app.move_selection(delta, snapshot, processes);
            KeyAction::Handled
        }
        PageUp => {
            app.move_selection(-10, snapshot, processes);
            KeyAction::Handled
        }
        PageDown => {
            app.move_selection(10, snapshot, processes);
            KeyAction::Handled
        }
        Home => {
            app.jump_selection(false, snapshot, processes);
            KeyAction::Handled
        }
        End => {
            app.jump_selection(true, snapshot, processes);
            KeyAction::Handled
        }
        Right | Enter => {
            if app.open_detail() {
                update_detail(app, collector);
            }
            KeyAction::Handled
        }
        Left | Esc => {
            if app.detail {
                app.close_detail();
            } else if app.tab == AppTab::Processes && !app.filter.is_empty() {
                app.clear_filter(processes);
            }
            KeyAction::Handled
        }
        _ => KeyAction::Ignored,
    }
}

/// Keys of the Russian and Ukrainian ЙЦУКЕН layouts, and the QWERTY key each one
/// sits on. The two strings are aligned character by character.
const LAYOUT_KEYS: &str = "ёйцукенгшщзхъфывапролджэячсмитьбюіїєґ";
const QWERTY_KEYS: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,.s]'`";

/// The key a character was typed on, as a QWERTY letter. Characters from
/// other layouts are returned unchanged.
fn qwerty_char(ch: char) -> char {
    let lower = ch.to_lowercase().next().unwrap_or(ch);
    let Some(index) = LAYOUT_KEYS.chars().position(|known| known == lower) else {
        return ch;
    };
    let qwerty = QWERTY_KEYS.chars().nth(index).unwrap_or(ch);
    if ch.is_uppercase() {
        qwerty.to_ascii_uppercase()
    } else {
        qwerty
    }
}

fn latin_layout(key: KeyEvent) -> KeyEvent {
    match key.code {
        KeyCode::Char(ch) => KeyEvent {
            code: KeyCode::Char(qwerty_char(ch)),
            ..key
        },
        _ => key,
    }
}

/// Rows moved by one arrow key press: Shift jumps ten, a plain arrow moves one.
fn arrow_step(modifiers: KeyModifiers) -> isize {
    if modifiers.contains(KeyModifiers::SHIFT) {
        10
    } else {
        1
    }
}

fn perform_kill(app: &mut App, collector: &mut Collector, force: bool) -> KeyAction {
    let Some(pid) = app.kill_pid else {
        app.cancel_kill();
        return KeyAction::Handled;
    };
    let start_time = app.kill_start;

    if pid == std::process::id() {
        return KeyAction::KillSelf {
            pid,
            start_time,
            force,
        };
    }

    let result = collector.kill_process(pid, start_time, force);
    let refresh = result.is_ok();
    app.finish_kill(result);

    if refresh {
        KeyAction::Refresh
    } else {
        KeyAction::Handled
    }
}

/// Leave the alternate screen, show the cursor and disable raw mode.
fn leave_screen(out: &mut impl Write) {
    let _ = execute!(out, LeaveAlternateScreen, cursor::Show);
    let _ = out.flush();
    let _ = terminal::disable_raw_mode();
}

fn update_detail(app: &mut App, collector: &Collector) {
    app.process_detail = if app.detail && app.tab == AppTab::Processes {
        app.selected_process
            .and_then(|pid| collector.process_detail(pid))
    } else {
        None
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_keys_act_as_the_qwerty_key_in_the_same_place() {
        assert_eq!(qwerty_char('р'), 'h');
        assert_eq!(qwerty_char('й'), 'q');
        assert_eq!(qwerty_char('н'), 'y');
        assert_eq!(qwerty_char('Ы'), 'S');
        assert_eq!(qwerty_char('і'), 's');
        assert_eq!(qwerty_char('1'), '1');
        assert_eq!(qwerty_char('x'), 'x');
    }

    #[test]
    fn russian_layout_runs_commands() {
        let mut collector = Collector::new(1);
        let snapshot = collector.snapshot();
        let processes = collector.processes().to_vec();
        let mut app = App::new();
        app.sync(&snapshot, &processes);

        let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
        handle_key(key('з'), &mut app, &snapshot, &processes, &mut collector);
        assert!(app.paused, "'з' is the 'p' key");
        handle_key(key('з'), &mut app, &snapshot, &processes, &mut collector);
        assert!(!app.paused);

        let ctrl_c = KeyEvent::new(KeyCode::Char('с'), KeyModifiers::CONTROL);
        assert!(matches!(
            handle_key(ctrl_c, &mut app, &snapshot, &processes, &mut collector),
            KeyAction::Quit
        ));
    }

    #[test]
    fn search_keeps_typed_russian_text() {
        let mut collector = Collector::new(1);
        let snapshot = collector.snapshot();
        let processes = collector.processes().to_vec();
        let mut app = App::new();
        app.set_tab(AppTab::Processes);
        app.sync(&snapshot, &processes);

        handle_key(
            KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
            &mut app,
            &snapshot,
            &processes,
            &mut collector,
        );
        handle_key(
            KeyEvent::new(KeyCode::Char('р'), KeyModifiers::NONE),
            &mut app,
            &snapshot,
            &processes,
            &mut collector,
        );
        assert_eq!(app.filter, "р");
    }

    #[test]
    fn shift_arrow_moves_ten_rows() {
        assert_eq!(arrow_step(KeyModifiers::NONE), 1);
        assert_eq!(arrow_step(KeyModifiers::SHIFT), 10);
    }

    #[test]
    fn shift_arrows_move_the_process_selection_by_ten() {
        let mut collector = Collector::new(1);
        let snapshot = collector.snapshot();
        let processes = collector.processes().to_vec();
        assert!(processes.len() > 10);

        let mut app = App::new();
        app.set_tab(AppTab::Processes);
        app.sync(&snapshot, &processes);

        let shift = |code| KeyEvent::new(code, KeyModifiers::SHIFT);
        handle_key(
            shift(KeyCode::Down),
            &mut app,
            &snapshot,
            &processes,
            &mut collector,
        );
        assert_eq!(app.process_list.cursor, 10);

        handle_key(
            shift(KeyCode::Up),
            &mut app,
            &snapshot,
            &processes,
            &mut collector,
        );
        assert_eq!(app.process_list.cursor, 0);
    }
}
