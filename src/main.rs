mod app;
mod cli;
mod clipboard;
mod config;
mod fs_entry;
mod fs_ops;
mod icons;
mod keybinds;
mod metadata;
mod openers;
mod preview;
mod search;
mod term_cwd;
mod theme;
mod ui;
mod updater;
mod video_preview;

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Result;
use clap::Parser;
use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind, KeyboardEnhancementFlags,
    MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Position;
use ratatui::{Terminal, TerminalOptions, Viewport};

use crate::app::{App, AppAction, InputMode};
use crate::cli::Args;
use crate::config::ExitBehavior;
use crate::openers::ResolvedOpener;
use crate::preview::clear_terminal_graphics;

struct QuitOutcome {
    change_dir: bool,
    exit_behavior: ExitBehavior,
}

static KEYBOARD_ENHANCEMENT_ENABLED: AtomicBool = AtomicBool::new(false);

type InlineTerminal = Terminal<CrosstermBackend<io::Stdout>>;

fn main() -> Result<()> {
    let args = Args::parse();
    if args.version {
        return updater::run_version();
    }
    if args.update {
        return updater::run_update();
    }
    let cwd_file = args.cwd_file.clone();
    let initial_cwd = std::env::current_dir().ok();
    let mut app = App::new(args)?;

    install_panic_hook();
    enable_terminal_modes()?;

    let mut emitted_cwd_osc = false;
    let run_result = run_event_loop(&mut app, &mut emitted_cwd_osc);

    if let Err(err) = restore_terminal_modes() {
        eprintln!("Failed to restore terminal: {err}");
    }

    match run_result {
        Ok(QuitOutcome {
            change_dir,
            exit_behavior,
        }) => {
            if emitted_cwd_osc && (!change_dir || cwd_file.is_none()) {
                if let Some(ref orig) = initial_cwd {
                    term_cwd::emit_cwd_osc_to_stdout(orig);
                }
            }
            match exit_behavior {
                ExitBehavior::Keep => {
                    println!();
                }
                ExitBehavior::List => {
                    let mut stdout = io::stdout().lock();
                    ui::write_listing(&app, &mut stdout)?;
                }
                ExitBehavior::Clear => {}
            }
            app.write_cwd_file(cwd_file.as_deref(), change_dir)?;
            Ok(())
        }
        Err(err) => {
            if app.uses_kitty_graphics() {
                let _ = clear_terminal_graphics(&mut io::stdout(), true);
            }
            if emitted_cwd_osc {
                if let Some(ref orig) = initial_cwd {
                    term_cwd::emit_cwd_osc_to_stdout(orig);
                }
            }
            Err(err)
        }
    }
}

fn run_event_loop(app: &mut App, emitted_cwd_osc: &mut bool) -> Result<QuitOutcome> {
    let mut current_height = app.desired_inline_height();
    let mut terminal = init_inline_terminal(current_height)?;
    let mut needs_redraw = true;
    let mut was_showing_loading = false;

    loop {
        app.ensure_image_picker_ready();
        let preview_updated = app.poll_preview_results();
        let metadata_updated = app.poll_metadata_results();
        let find_updated = app.poll_find_results();
        let messages_pruned = app.prune_expired_entry_messages();
        let status_pruned = app.prune_expired_status_message();
        let cleared_graphics = app.take_pending_graphics_clear();
        if cleared_graphics {
            clear_terminal_graphics(&mut io::stdout(), app.uses_kitty_graphics())?;
        }
        let showing_loading = app.should_show_preview_loading();
        if preview_updated
            || metadata_updated
            || find_updated
            || messages_pruned
            || status_pruned
            || cleared_graphics
            || (showing_loading != was_showing_loading)
        {
            needs_redraw = true;
        }

        let target_height = app.desired_inline_height();
        if target_height != current_height {
            if app.uses_kitty_graphics() {
                clear_terminal_graphics(&mut io::stdout(), true)?;
                app.handle_graphics_cleared();
            }
            let origin = terminal.get_frame().area().as_position();
            terminal.clear()?;
            terminal.set_cursor_position(origin)?;
            terminal = init_inline_terminal(target_height)?;
            current_height = target_height;
            needs_redraw = true;
        }

        if needs_redraw {
            terminal.draw(|frame| ui::draw(frame, app))?;
            needs_redraw = false;
            was_showing_loading = app.should_show_preview_loading();
        }

        let worker_busy = app.preview_in_flight || app.metadata_in_flight || app.find_in_flight;
        let next_expiry = match (
            app.next_entry_message_expiry(),
            app.next_status_message_expiry(),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let poll_timeout = match (worker_busy, next_expiry) {
            (true, Some(rem)) => {
                Some(Duration::from_millis(16).min(rem.max(Duration::from_millis(1))))
            }
            (true, None) => Some(Duration::from_millis(16)),
            (false, Some(rem)) => Some(rem.max(Duration::from_millis(1))),
            (false, None) => None,
        };
        if let Some(timeout) = poll_timeout {
            if !event::poll(timeout)? {
                continue;
            }
        }

        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                needs_redraw = true;
                match app.handle_key(key) {
                    AppAction::Quit {
                        change_dir,
                        exit_behavior,
                    } => {
                        if app.uses_kitty_graphics() {
                            clear_terminal_graphics(&mut io::stdout(), true)?;
                        }
                        match exit_behavior {
                            ExitBehavior::Keep => {
                                finalize_inline_exit(&mut terminal)?;
                            }
                            ExitBehavior::List => {
                                app.prepare_list_on_exit();
                                clear_inline_exit(&mut terminal)?;
                            }
                            ExitBehavior::Clear => {
                                clear_inline_exit(&mut terminal)?;
                            }
                        }
                        return Ok(QuitOutcome {
                            change_dir,
                            exit_behavior,
                        });
                    }
                    AppAction::RunOpener { opener, paths } => {
                        if app.uses_kitty_graphics() {
                            clear_terminal_graphics(&mut io::stdout(), true)?;
                            app.handle_graphics_cleared();
                        }
                        let origin = terminal.get_frame().area().as_position();
                        terminal.clear()?;
                        terminal.set_cursor_position(origin)?;
                        restore_terminal_modes()?;

                        if opener.is_blocking() {
                            term_cwd::emit_cwd_osc_to_stdout(&app.current_dir);
                            *emitted_cwd_osc = true;
                        }

                        let run_result = match opener {
                            ResolvedOpener::BuiltinEdit => launch_editor(&paths, &app.current_dir),
                            ResolvedOpener::Command { ref run, .. } => {
                                openers::run_blocking_command(run, &paths, &app.current_dir)
                            }
                            ResolvedOpener::BuiltinSystem => Ok(()),
                        };

                        enable_terminal_modes()?;
                        let target_label = if paths.len() == 1 {
                            paths[0]
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| paths[0].display().to_string())
                        } else {
                            format!("{} items", paths.len())
                        };
                        if let Err(err) = run_result {
                            app.set_status_message(format!("Opener error: {err}"));
                        } else if let Err(err) = app.load_directory(None) {
                            app.set_status_message(format!("Reload error: {err}"));
                        } else {
                            let verb = match opener {
                                ResolvedOpener::BuiltinEdit => "Edited",
                                _ => "Opened",
                            };
                            app.set_status_message(format!("{verb} {target_label}"));
                        }

                        current_height = app.desired_inline_height();
                        terminal = init_inline_terminal(current_height)?;
                    }
                    AppAction::None => {}
                }
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => {
                    if app.input_mode == InputMode::Help {
                        app.scroll_help(-1);
                    } else {
                        app.move_selection(-1);
                    }
                    needs_redraw = true;
                }
                MouseEventKind::ScrollDown => {
                    if app.input_mode == InputMode::Help {
                        app.scroll_help(1);
                    } else {
                        app.move_selection(1);
                    }
                    needs_redraw = true;
                }
                _ => {}
            },
            Event::Resize(_, _) => {
                if app.uses_kitty_graphics() {
                    clear_terminal_graphics(&mut io::stdout(), true)?;
                    app.handle_graphics_cleared();
                }
                needs_redraw = true;
            }
            _ => {}
        }
    }
}

fn init_inline_terminal(height: u16) -> io::Result<InlineTerminal> {
    Terminal::with_options(
        CrosstermBackend::new(io::stdout()),
        TerminalOptions {
            viewport: Viewport::Inline(height),
        },
    )
}

fn enable_terminal_modes() -> io::Result<()> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnableMouseCapture)?;
    if supports_keyboard_enhancement().unwrap_or(false)
        && execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
        .is_ok()
    {
        KEYBOARD_ENHANCEMENT_ENABLED.store(true, Ordering::SeqCst);
    }
    Ok(())
}

fn restore_terminal_modes() -> io::Result<()> {
    let enhance_res = if KEYBOARD_ENHANCEMENT_ENABLED.swap(false, Ordering::SeqCst) {
        execute!(io::stdout(), PopKeyboardEnhancementFlags)
    } else {
        Ok(())
    };
    let mouse_res = execute!(io::stdout(), DisableMouseCapture, Show);
    let raw_res = disable_raw_mode();
    enhance_res.and(mouse_res).and(raw_res)
}

fn clear_inline_exit(terminal: &mut InlineTerminal) -> io::Result<()> {
    let origin = terminal.get_frame().area().as_position();
    terminal.clear()?;
    terminal.set_cursor_position(origin)?;
    terminal.show_cursor()?;
    terminal.backend_mut().flush()?;
    Ok(())
}

fn finalize_inline_exit(terminal: &mut InlineTerminal) -> io::Result<()> {
    let area = terminal.get_frame().area();
    let last_row = area.bottom().saturating_sub(1);
    terminal.set_cursor_position(Position::new(0, last_row))?;
    terminal.show_cursor()?;
    terminal.backend_mut().flush()?;
    Ok(())
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal_modes();
        default_hook(info);
    }));
}

fn launch_editor(paths: &[PathBuf], cwd: &Path) -> io::Result<()> {
    let configured = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("EDITOR").ok().filter(|s| !s.trim().is_empty()));

    if let Some(editor_cmd) = configured {
        let mut parts = editor_cmd.split_whitespace();
        if let Some(program) = parts.next() {
            let status = Command::new(program)
                .args(parts)
                .args(paths)
                .current_dir(cwd)
                .status()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "{program} exited with status {status}"
                )));
            }
            return Ok(());
        }
    }

    #[cfg(windows)]
    let fallbacks: &[&str] = &["nvim", "vim", "notepad"];
    #[cfg(not(windows))]
    let fallbacks: &[&str] = &["vi", "nano"];

    for fallback in fallbacks {
        match Command::new(fallback).args(paths).current_dir(cwd).status() {
            Ok(status) => {
                if !status.success() {
                    return Err(io::Error::other(format!(
                        "{fallback} exited with status {status}"
                    )));
                }
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "No editor found ($VISUAL, $EDITOR, or {})",
            fallbacks.join(", ")
        ),
    ))
}
