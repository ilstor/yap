//! The terminal UI.
//!
//! State and key handling live here and know nothing about drawing; drawing
//! lives in `render` and knows nothing about input. That split is what keeps a
//! TUI testable — the interesting behaviour is asserted here as plain Rust, and
//! `render` is covered by a snapshot of what a terminal would receive.

mod app;
pub(crate) mod clipboard;
pub(crate) mod editor;
pub(crate) mod highlight;
mod render;
mod theme;

pub use app::{App, BODY_VIEW_CAP, MouseCursor};
pub use theme::Theme;

use std::io::{IsTerminal, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::ExecutableCommand;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::terminal::supports_keyboard_enhancement;

use crate::debug_log::DebugLog;
use crate::engine;
use crate::model::ResponseRecord;
use crate::script::{self, ScriptOutcome};
use crate::store::{DirSettings, Store};
use crate::workspace::Workspace;

/// What the UI was asked to start with.
#[derive(Debug, Default)]
pub struct UiOptions {
    pub env: Option<String>,
    pub workspace: Option<Workspace>,
    pub folder: Option<String>,
    pub theme: Theme,
    pub debug_log: Option<DebugLog>,
}

/// Build an initialized [`App`] from resolved [`UiOptions`].
pub fn build_app(store: &Store, options: UiOptions) -> Result<App> {
    let mut app = match options.workspace {
        Some(workspace) => App::load_workspace(workspace, options.env.as_deref())?,
        None => App::load(store, options.env.as_deref())?,
    };
    app.set_theme(options.theme);
    if let Some(folder) = options.folder.as_deref()
        && !folder.is_empty()
        && app.has_dir(folder)
    {
        app.enter_dir(folder);
    }
    Ok(app)
}

/// Anything the background worker can come back with.
enum WorkerMessage {
    Done {
        record: Box<ResponseRecord>,
        script: ScriptOutcome,
        cached_body: Option<app::CachedResponseBody>,
    },
    Failed(String),
}

/// A short poll interval: low enough that typing and scrolling feel instant,
/// long enough that an idle UI costs nothing.
const TICK: Duration = Duration::from_millis(60);

/// Enable Kitty keyboard protocol disambiguation when the terminal supports it.
///
/// This allows Unix terminals that support the protocol (Ghostty, Kitty,
/// WezTerm, Alacritty, iTerm2 3.5+, etc.) to report modified `Enter` keys like
/// `Ctrl+Enter` instead of collapsing them to plain `Enter`.
const KEYBOARD_ENHANCEMENT_FLAGS: KeyboardEnhancementFlags =
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;

fn write_mouse_cursor(writer: &mut impl Write, cursor: MouseCursor) -> std::io::Result<()> {
    writer.write_all(cursor.osc22_sequence().as_bytes())?;
    writer.flush()
}

fn reset_mouse_cursor() -> std::io::Result<()> {
    write_mouse_cursor(&mut std::io::stdout(), MouseCursor::Default)
}

fn install_cursor_panic_hook() {
    static HOOK_INSTALLED: std::sync::Once = std::sync::Once::new();
    HOOK_INSTALLED.call_once(|| {
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = reset_mouse_cursor();
            let _ = std::io::stdout().execute(DisableBracketedPaste);
            let _ = std::io::stdout().execute(DisableMouseCapture);
            prev_hook(info);
        }));
    });
}

fn enable_keyboard_enhancement() -> bool {
    if !matches!(supports_keyboard_enhancement(), Ok(true)) {
        return false;
    }
    std::io::stdout()
        .execute(PushKeyboardEnhancementFlags(KEYBOARD_ENHANCEMENT_FLAGS))
        .is_ok()
}

pub fn run(store: &Store, options: UiOptions) -> Result<DirSettings> {
    // crossterm is perfectly happy to "enter the alternate screen" on a pipe,
    // which leaves a draw loop spinning forever with nobody watching
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        anyhow::bail!(
            "`yap ui` needs a terminal on stdin and stdout; use `yap run <request>` in scripts and pipes"
        );
    }

    let debug_log = options.debug_log.clone();
    let mut app = build_app(store, options)?;
    if let Some(log) = &debug_log {
        app.note(&format!("debug log: {}", log.path().display()));
    }

    // installs raw mode, the alternate screen and a panic hook that puts the
    // terminal back the way it was found. try_init rather than init so that a
    // pipe instead of a terminal is an error message, not a panic.
    let mut terminal = match ratatui::try_init() {
        Ok(terminal) => terminal,
        Err(error) => {
            return Err(anyhow::Error::new(error).context("could not take over the terminal"));
        }
    };
    install_cursor_panic_hook();
    let keyboard_enhanced = enable_keyboard_enhancement();
    let _ = std::io::stdout().execute(EnableBracketedPaste);
    if app.mouse_capture() {
        let _ = std::io::stdout().execute(EnableMouseCapture);
    }
    let result = event_loop(&mut terminal, &mut app, keyboard_enhanced, debug_log);
    // whatever happened above, pointer cursor, keyboard enhancement, bracketed paste, mouse capture and terminal go back to normal
    let _ = reset_mouse_cursor();
    if keyboard_enhanced {
        let _ = std::io::stdout().execute(PopKeyboardEnhancementFlags);
    }
    let _ = std::io::stdout().execute(DisableBracketedPaste);
    let _ = std::io::stdout().execute(DisableMouseCapture);
    ratatui::restore();
    result?;
    Ok(app.dir_settings())
}

fn event_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    keyboard_enhanced: bool,
    debug_log: Option<DebugLog>,
) -> std::io::Result<()> {
    let (tx, rx) = mpsc::channel::<WorkerMessage>();
    let mut worker: Option<thread::JoinHandle<()>> = None;
    let mut hit_map = app::HitMap::default();
    let mut mouse_enabled = app.mouse_capture();
    let mut last_cursor = MouseCursor::Default;

    loop {
        if app.mouse_capture() != mouse_enabled {
            mouse_enabled = app.mouse_capture();
            if mouse_enabled {
                let _ = std::io::stdout().execute(EnableMouseCapture);
            } else {
                if last_cursor != MouseCursor::Default {
                    let _ = reset_mouse_cursor();
                    last_cursor = MouseCursor::Default;
                }
                app.clear_mouse_pos();
                let _ = std::io::stdout().execute(DisableMouseCapture);
            }
        }

        terminal.draw(|frame| {
            hit_map = render::draw(frame, app);
        })?;
        app.sync_scroll_bounds(hit_map.request_max_scroll, hit_map.response_max_scroll);
        let gutter = app.body_editor_gutter_width();
        let text_width = (hit_map.body_editor_inner.width as usize).saturating_sub(gutter);
        app.sync_body_editor_viewport(
            hit_map.body_editor_scroll,
            hit_map.body_editor_inner.height as usize,
            text_width,
        );
        let desired_cursor = if mouse_enabled {
            app.mouse_cursor(&hit_map)
        } else {
            MouseCursor::Default
        };
        if desired_cursor != last_cursor {
            let _ = write_mouse_cursor(&mut std::io::stdout(), desired_cursor);
            last_cursor = desired_cursor;
        }
        if app.quit {
            app.flush_dirty_quietly();
            return Ok(());
        }

        app.maybe_autosave();

        // a response that arrived since the last frame
        if let Ok(message) = rx.try_recv() {
            match message {
                WorkerMessage::Done {
                    record,
                    script,
                    cached_body,
                } => app.finish_request_with_script_and_cache(*record, script, cached_body),
                WorkerMessage::Failed(error) => app.fail_request(&error),
            }
            worker = None;
        }

        if app.pending() {
            app.advance_spinner();
        }

        // ask to run: execute global setup + pre-request scripts, prepare, send,
        // and execute post-response scripts on a background worker thread.
        if let Some(job) = app.take_run_job() {
            if worker.is_some() {
                app.note("a request is already running; yap cannot cancel one yet");
            } else {
                let tx = tx.clone();
                let worker_debug_log = debug_log.clone();
                worker = Some(thread::spawn(move || {
                    let mut pre_outcome = script::run_pre_scripts(
                        &job.global_scripts,
                        &job.pre_scripts,
                        job.base_dir.as_deref(),
                        &job.env,
                        &job.globals,
                        &job.request,
                    );

                    let mut eff_env = job.env.clone();
                    for (k, v) in &pre_outcome.globals {
                        eff_env.set(k, v);
                    }
                    for (k, v) in &pre_outcome.request_vars {
                        eff_env.set(k, v);
                    }

                    let prepared = if job.render_body {
                        engine::prepare(&job.request, &eff_env)
                    } else {
                        engine::prepare_raw_body(&job.request, &eff_env)
                    };

                    let message = match prepared {
                        Ok(prepared) => match engine::send_with_debug(
                            &prepared,
                            &job.source_ref,
                            worker_debug_log.as_ref(),
                        ) {
                            Ok(executed) => {
                                let post_outcome = script::run_post_scripts(
                                    &job.post_scripts,
                                    job.base_dir.as_deref(),
                                    &eff_env,
                                    &pre_outcome.globals,
                                    &executed.record,
                                );
                                pre_outcome.merge_post(post_outcome);
                                let cached_body = app::format_response_body(&executed.record);
                                WorkerMessage::Done {
                                    record: Box::new(executed.record),
                                    script: pre_outcome,
                                    cached_body,
                                }
                            }
                            Err(error) => WorkerMessage::Failed(error.to_string()),
                        },
                        Err(error) => {
                            if let Some(log) = &worker_debug_log {
                                log.log_prepare_error(&job.source_ref, &error.to_string());
                            }
                            WorkerMessage::Failed(error.to_string())
                        }
                    };
                    let _ = tx.send(message);
                }));
                app.start_request();
            }
        }

        if let Some((content, ext)) = app.take_editor_request() {
            if last_cursor != MouseCursor::Default {
                let _ = reset_mouse_cursor();
                last_cursor = MouseCursor::Default;
            }
            if keyboard_enhanced {
                let _ = std::io::stdout().execute(PopKeyboardEnhancementFlags);
            }
            let _ = std::io::stdout().execute(DisableBracketedPaste);
            if mouse_enabled {
                let _ = std::io::stdout().execute(DisableMouseCapture);
            }
            ratatui::restore();
            let edit_result = run_external_editor(&content, &ext);
            *terminal = ratatui::try_init()?;
            if keyboard_enhanced {
                let _ = std::io::stdout()
                    .execute(PushKeyboardEnhancementFlags(KEYBOARD_ENHANCEMENT_FLAGS));
            }
            let _ = std::io::stdout().execute(EnableBracketedPaste);
            if app.mouse_capture() {
                let _ = std::io::stdout().execute(EnableMouseCapture);
            }
            match edit_result {
                Ok(updated) => app.apply_edited_body(updated),
                Err(error) => app.note(&format!("editor failed: {error}")),
            }
            continue;
        }

        if event::poll(TICK)? {
            match event::read()? {
                Event::Key(key)
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
                {
                    app.handle_key(key.code, key.modifiers);
                }
                Event::Mouse(mouse) => {
                    app.handle_mouse(mouse, &hit_map);
                }
                Event::Paste(text) => {
                    app.handle_paste(&text);
                }
                _ => {}
            }
        }
    }
}

fn run_external_editor(content: &str, ext: &str) -> std::io::Result<String> {
    let temp_path = std::env::temp_dir().join(format!("yap-body-{}.{ext}", uuid::Uuid::new_v4()));
    std::fs::write(&temp_path, content)?;

    let editor_cmd = std::env::var("VISUAL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });

    let mut parts = editor_cmd.split_whitespace();
    let program = parts.next().unwrap_or("vi");
    let args: Vec<&str> = parts.collect();

    let status = std::process::Command::new(program)
        .args(&args)
        .arg(&temp_path)
        .status();

    let read_result = match status {
        Ok(s) if s.success() => std::fs::read_to_string(&temp_path),
        Ok(s) => Err(std::io::Error::other(format!(
            "`{program}` exited with status {s}"
        ))),
        Err(err) => Err(err),
    };

    let _ = std::fs::remove_file(&temp_path);
    read_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc22_sequences_use_w3c_names_and_st_terminator() {
        assert_eq!(MouseCursor::Default.osc22_sequence(), "\x1b]22;\x1b\\");
        assert_eq!(MouseCursor::Text.osc22_sequence(), "\x1b]22;text\x1b\\");
        assert_eq!(
            MouseCursor::Pointer.osc22_sequence(),
            "\x1b]22;pointer\x1b\\"
        );
        assert_eq!(
            MouseCursor::NsResize.osc22_sequence(),
            "\x1b]22;ns-resize\x1b\\"
        );
    }

    #[test]
    fn write_mouse_cursor_emits_expected_osc22_bytes() {
        let mut buf = Vec::new();
        write_mouse_cursor(&mut buf, MouseCursor::Text).unwrap();
        write_mouse_cursor(&mut buf, MouseCursor::Pointer).unwrap();
        write_mouse_cursor(&mut buf, MouseCursor::NsResize).unwrap();
        write_mouse_cursor(&mut buf, MouseCursor::Default).unwrap();
        assert_eq!(
            String::from_utf8(buf).unwrap(),
            "\x1b]22;text\x1b\\\x1b]22;pointer\x1b\\\x1b]22;ns-resize\x1b\\\x1b]22;\x1b\\"
        );
    }
}
