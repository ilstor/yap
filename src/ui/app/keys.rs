use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::edit_keys::has_non_text_modifier;
use super::types::{EditMode, Pane, RequestTab};

impl App {
    // ---- keys --------------------------------------------------------------

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('c' | 'C') => {
                    self.flush_dirty_quietly();
                    self.quit = true;
                    return;
                }
                KeyCode::Char('b' | 'B') => {
                    self.toggle_sidebar();
                    return;
                }
                KeyCode::Enter | KeyCode::Char('r' | 'R')
                    if !self.method_picker_open
                        && !self.env_picker_open
                        && !self.theme_picker_open
                        && self.add_dialog.is_none() =>
                {
                    if self.commit_active_edit_for_run() {
                        self.run_requested = true;
                    }
                    return;
                }
                _ => {}
            }
        }
        if self.add_dialog.is_some() {
            self.handle_add_dialog_key(code, modifiers);
            return;
        }
        if self.method_picker_open {
            if !has_non_text_modifier(modifiers) {
                self.handle_method_picker_key(code);
            }
            return;
        }
        if !matches!(self.edit, EditMode::None) {
            self.handle_edit_key(code, modifiers);
            return;
        }
        if self.env_picker_open {
            if !has_non_text_modifier(modifiers) {
                self.handle_env_picker_key(code);
            }
            return;
        }
        if self.theme_picker_open {
            if !has_non_text_modifier(modifiers) {
                self.handle_theme_picker_key(code);
            }
            return;
        }
        if self.filtering {
            self.handle_filter_key(code, modifiers);
            return;
        }
        self.message = None;

        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('s' | 'S') => self.save_selected(),
                KeyCode::Char('d' | 'D') => self.duplicate_selected_request(),
                KeyCode::Char('e' | 'E') if self.selected_entry_index().is_some() => {
                    self.editor_requested = true;
                }
                _ => {}
            }
            return;
        }
        if has_non_text_modifier(modifiers) {
            return;
        }

        match code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.flush_dirty_quietly();
                self.quit = true;
            }
            KeyCode::Tab => self.next_focus(),
            KeyCode::BackTab => self.prev_focus(),
            KeyCode::Char('\\') => self.toggle_sidebar(),

            // Navigation / scrolling depend on focused pane.
            KeyCode::Char('j') | KeyCode::Down if self.focus == Pane::List => {
                self.move_selection(1)
            }
            KeyCode::Char('k') | KeyCode::Up if self.focus == Pane::List => self.move_selection(-1),
            KeyCode::Char('j') | KeyCode::Down if self.focus == Pane::Request => {
                self.navigate_request_pane(1)
            }
            KeyCode::Char('k') | KeyCode::Up if self.focus == Pane::Request => {
                self.navigate_request_pane(-1)
            }
            KeyCode::Up | KeyCode::Down if self.focus == Pane::Url => self.open_method_picker(),
            KeyCode::Char('j') | KeyCode::Down => self.scroll_focused(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_focused(-1),
            KeyCode::PageDown => self.scroll_focused(10),
            KeyCode::PageUp => self.scroll_focused(-10),

            // Navigate directories in List; switch tabs in Request/Response.
            KeyCode::Char('h') | KeyCode::Left => match self.focus {
                Pane::List => self.go_up_dir(),
                Pane::Url => {}
                Pane::Request => self.set_request_tab(self.request_tab.prev()),
                Pane::Response => self.toggle_response_tab(),
            },
            KeyCode::Backspace if self.focus == Pane::List => self.go_up_dir(),
            KeyCode::Char('l') | KeyCode::Right => match self.focus {
                Pane::List => {
                    self.activate_selected_list_item();
                }
                Pane::Url => {}
                Pane::Request => self.set_request_tab(self.request_tab.next()),
                Pane::Response => self.toggle_response_tab(),
            },
            KeyCode::Char(' ') if self.focus == Pane::List => {
                self.open_add_dialog();
            }

            // Direct Postman request tabs (1–6) and [ / ] tab cycling.
            KeyCode::Char('1') => self.set_request_tab(RequestTab::Headers),
            KeyCode::Char('2') => self.set_request_tab(RequestTab::Body),
            KeyCode::Char('3') => self.set_request_tab(RequestTab::Pre),
            KeyCode::Char('4') => self.set_request_tab(RequestTab::Post),
            KeyCode::Char('5') => self.set_request_tab(RequestTab::Global),
            KeyCode::Char('6') => self.set_request_tab(RequestTab::Resolved),
            KeyCode::Char('[') => self.set_request_tab(self.request_tab.prev()),
            KeyCode::Char(']') => self.set_request_tab(self.request_tab.next()),
            KeyCode::Char('p') => self.toggle_view(),
            KeyCode::Char('H') => self.toggle_response_tab(),

            // Interactive editing keys.
            KeyCode::Char('m') => self.cycle_method(),
            KeyCode::Char('u') => self.start_url_edit(),
            KeyCode::Char('a') => self.start_add_for_current_tab(),
            KeyCode::Char('i') => self.start_edit_for_current_tab(),
            KeyCode::Char('d') => self.delete_selected_kv(),
            KeyCode::Delete => {
                if self.focus == Pane::List {
                    self.delete_selected_request();
                } else {
                    self.delete_selected_kv();
                }
            }
            KeyCode::Char('b') => self.start_body_edit(),

            // Enter opens directory in List, or jumps to URL pane for editing on a request;
            // Ctrl+Enter sends from any pane.
            KeyCode::Enter => {
                if self.focus == Pane::List {
                    if !self.activate_selected_list_item() && self.selected_entry_index().is_some()
                    {
                        self.focus = Pane::Url;
                        self.start_url_edit();
                    }
                } else if self.focus == Pane::Url {
                    self.start_url_edit();
                } else if self.focus == Pane::Request && self.request_tab != RequestTab::Resolved {
                    self.start_edit_for_current_tab();
                } else if self.selected_entry_index().is_some() {
                    self.set_request_tab(RequestTab::Body);
                    self.start_body_edit();
                }
            }
            KeyCode::Char('R') => self.reload(),

            // Environments: `e` cycles quickly, `E` opens switcher & variable inspector.
            KeyCode::Char('e') => self.cycle_environment(),
            KeyCode::Char('E') => self.open_env_picker(),
            KeyCode::Char('T') => self.cycle_theme(),

            KeyCode::Char('c') => self.clear_response(),
            KeyCode::Char('M') => {
                self.mouse_capture = !self.mouse_capture;
                if self.mouse_capture {
                    self.note("mouse capture: on");
                } else {
                    self.last_mouse_pos = None;
                    self.note("mouse capture: off (terminal text selection enabled)");
                }
            }
            KeyCode::Char('?') => self.show_help = !self.show_help,
            KeyCode::Char('/') => {
                self.sidebar_collapsed = false;
                self.filtering = true;
                self.message = None;
            }
            _ => {}
        }
    }
}
