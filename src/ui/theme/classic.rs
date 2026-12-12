//! Classic terminal and DOS-era palettes (`Default`, `Norton`, `Borland`).

use ratatui::style::{Color, Modifier, Style};

use super::ThemePalette;

impl ThemePalette {
    pub(super) const fn default_theme() -> Self {
        Self {
            base: Style::new(),
            top_bar: Style::new(),
            top_bar_title: Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            status_bar: Style::new(),

            sidebar_toggle_collapsed: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            theme_badge: Style::new().fg(Color::Cyan),
            env_badge_active: Style::new()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
            env_badge_none: Style::new().fg(Color::DarkGray),

            panel_focused: Style::new().fg(Color::Cyan),
            panel_unfocused: Style::new().fg(Color::DarkGray),
            panel_editing: Style::new().fg(Color::Yellow),
            pane_separator: Style::new().fg(Color::DarkGray),
            pane_separator_dragging: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),

            collection_header: Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            collection_header_selected: Style::new()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
            file_divider: Style::new()
                .fg(Color::DarkGray)
                .add_modifier(Modifier::ITALIC),
            row_selected: Style::new()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
            kv_selected_bg: Style::new().bg(Color::DarkGray),
            kv_marker_selected: Style::new().fg(Color::Yellow),
            kv_marker_unselected: Style::new().fg(Color::DarkGray),
            kv_key: Style::new().fg(Color::Cyan),
            dirty_marker: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(Color::DarkGray),
            error: Style::new().fg(Color::Red),
            error_bold: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(Color::Gray),

            send_idle: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(Color::Cyan),
            syn_string: Style::new().fg(Color::Green),
            syn_number: Style::new().fg(Color::Yellow),
            syn_bool_null: Style::new().fg(Color::Magenta),
            syn_keyword: Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            syn_comment: Style::new().fg(Color::DarkGray).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(Color::Gray),
            indent_guide: Style::new().fg(Color::DarkGray),
            indent_guide_active: Style::new().fg(Color::Gray),
            bracket_match: Style::new()
                .fg(Color::White)
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(Color::White).bg(Color::DarkGray),
            cursor_secondary: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(Color::Cyan),
            env_active: Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(Color::Yellow),
            line_num_active: Style::new().fg(Color::Yellow),
            line_num_inactive: Style::new().fg(Color::DarkGray),
            scrollbar_track: Style::new().fg(Color::DarkGray),
            scrollbar_thumb: Style::new().fg(Color::Cyan),
            scrollbar_thumb_active: Style::new().fg(Color::Yellow),

            method_get: Color::Green,
            method_post: Color::Yellow,
            method_put: Color::Blue,
            method_patch: Color::Magenta,
            method_delete: Color::Red,
            method_other: Color::Cyan,

            status_2xx: Color::Green,
            status_3xx: Color::Cyan,
            status_4xx: Color::Yellow,
            status_5xx: Color::Red,
        }
    }

    /// Classic Norton Commander palette: deep blue panels, cyan selection bars and
    /// borders, bright yellow accents, and high-contrast status/method colors.
    pub(super) const fn norton_theme() -> Self {
        Self {
            base: Style::new().fg(Color::White).bg(Color::Blue),
            top_bar: Style::new().fg(Color::Black).bg(Color::Cyan),
            top_bar_title: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            status_bar: Style::new().fg(Color::White).bg(Color::Black),

            sidebar_toggle_collapsed: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            theme_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            env_badge_active: Style::new()
                .fg(Color::Black)
                .bg(Color::LightGreen)
                .add_modifier(Modifier::BOLD),
            env_badge_none: Style::new().fg(Color::Black).bg(Color::Cyan),

            panel_focused: Style::new().fg(Color::Yellow),
            panel_unfocused: Style::new().fg(Color::Cyan),
            panel_editing: Style::new().fg(Color::LightYellow),
            pane_separator: Style::new().fg(Color::Cyan),
            pane_separator_dragging: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),

            collection_header: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            collection_header_selected: Style::new()
                .bg(Color::Cyan)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            file_divider: Style::new()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::ITALIC),
            row_selected: Style::new()
                .bg(Color::Cyan)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            kv_selected_bg: Style::new().bg(Color::Cyan).fg(Color::Black),
            kv_marker_selected: Style::new().fg(Color::Yellow).bg(Color::Cyan),
            kv_marker_unselected: Style::new().fg(Color::Cyan),
            kv_key: Style::new().fg(Color::LightCyan),
            dirty_marker: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(Color::Gray),
            error: Style::new().fg(Color::LightRed),
            error_bold: Style::new()
                .fg(Color::LightRed)
                .add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(Color::White),

            send_idle: Style::new()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(Color::LightCyan),
            syn_string: Style::new().fg(Color::LightGreen),
            syn_number: Style::new().fg(Color::Yellow),
            syn_bool_null: Style::new().fg(Color::LightMagenta),
            syn_keyword: Style::new()
                .fg(Color::LightYellow)
                .add_modifier(Modifier::BOLD),
            syn_comment: Style::new().fg(Color::Gray).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(Color::Cyan),
            indent_guide: Style::new().fg(Color::Gray),
            indent_guide_active: Style::new().fg(Color::LightCyan),
            bracket_match: Style::new()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(Color::Black).bg(Color::Cyan),
            cursor_secondary: Style::new()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            env_active: Style::new()
                .fg(Color::LightGreen)
                .add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(Color::Yellow),
            line_num_active: Style::new().fg(Color::Yellow),
            line_num_inactive: Style::new().fg(Color::Cyan),
            scrollbar_track: Style::new().fg(Color::Cyan).bg(Color::Blue),
            scrollbar_thumb: Style::new().fg(Color::LightCyan).bg(Color::Blue),
            scrollbar_thumb_active: Style::new().fg(Color::Yellow).bg(Color::Blue),

            method_get: Color::LightGreen,
            method_post: Color::Yellow,
            method_put: Color::LightCyan,
            method_patch: Color::LightMagenta,
            method_delete: Color::LightRed,
            method_other: Color::White,

            status_2xx: Color::LightGreen,
            status_3xx: Color::LightCyan,
            status_4xx: Color::Yellow,
            status_5xx: Color::LightRed,
        }
    }

    /// Borland Turbo Pascal / Turbo Vision IDE palette: light-gray menu/status
    /// bars with red hotkeys, deep blue workspace, white active borders, and
    /// green selection bars.
    pub(super) const fn borland_theme() -> Self {
        Self {
            base: Style::new().fg(Color::White).bg(Color::Blue),
            top_bar: Style::new().fg(Color::Black).bg(Color::Gray),
            top_bar_title: Style::new()
                .fg(Color::Black)
                .bg(Color::Gray)
                .add_modifier(Modifier::BOLD),
            status_bar: Style::new().fg(Color::Black).bg(Color::Gray),

            sidebar_toggle_collapsed: Style::new()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new()
                .fg(Color::Red)
                .bg(Color::Gray)
                .add_modifier(Modifier::BOLD),
            theme_badge: Style::new()
                .fg(Color::White)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD),
            env_badge_active: Style::new()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
            env_badge_none: Style::new().fg(Color::Black).bg(Color::Gray),

            panel_focused: Style::new().fg(Color::White),
            panel_unfocused: Style::new().fg(Color::Cyan),
            panel_editing: Style::new().fg(Color::Yellow),
            pane_separator: Style::new().fg(Color::Cyan),
            pane_separator_dragging: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),

            collection_header: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            collection_header_selected: Style::new()
                .bg(Color::Green)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            file_divider: Style::new()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::ITALIC),
            row_selected: Style::new()
                .bg(Color::Green)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            kv_selected_bg: Style::new().bg(Color::Green).fg(Color::Black),
            kv_marker_selected: Style::new().fg(Color::Yellow).bg(Color::Green),
            kv_marker_unselected: Style::new().fg(Color::Cyan),
            kv_key: Style::new().fg(Color::LightCyan),
            dirty_marker: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(Color::Gray),
            error: Style::new().fg(Color::LightRed),
            error_bold: Style::new()
                .fg(Color::LightRed)
                .add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(Color::Black)
                .bg(Color::Gray)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(Color::White),

            send_idle: Style::new()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(Color::LightCyan),
            syn_string: Style::new().fg(Color::LightGreen),
            syn_number: Style::new().fg(Color::Yellow),
            syn_bool_null: Style::new().fg(Color::LightMagenta),
            syn_keyword: Style::new().fg(Color::White).add_modifier(Modifier::BOLD),
            syn_comment: Style::new().fg(Color::Gray).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(Color::Cyan),
            indent_guide: Style::new().fg(Color::Gray),
            indent_guide_active: Style::new().fg(Color::LightCyan),
            bracket_match: Style::new()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(Color::Black).bg(Color::Green),
            cursor_secondary: Style::new()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            env_active: Style::new()
                .fg(Color::LightGreen)
                .add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(Color::Yellow),
            line_num_active: Style::new().fg(Color::Yellow),
            line_num_inactive: Style::new().fg(Color::Cyan),
            scrollbar_track: Style::new().fg(Color::Gray).bg(Color::Blue),
            scrollbar_thumb: Style::new().fg(Color::White).bg(Color::Blue),
            scrollbar_thumb_active: Style::new().fg(Color::Yellow).bg(Color::Blue),

            method_get: Color::LightGreen,
            method_post: Color::Yellow,
            method_put: Color::LightCyan,
            method_patch: Color::LightMagenta,
            method_delete: Color::LightRed,
            method_other: Color::White,

            status_2xx: Color::LightGreen,
            status_3xx: Color::LightCyan,
            status_4xx: Color::Yellow,
            status_5xx: Color::LightRed,
        }
    }
}
