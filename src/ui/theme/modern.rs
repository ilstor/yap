//! Modern and specialized RGB palettes (`Amber`, `Dracula`).

use ratatui::style::{Color, Modifier, Style};

use super::ThemePalette;

impl ThemePalette {
    /// Monochrome P3 amber CRT phosphor palette.
    pub(super) const fn amber_theme() -> Self {
        const BG: Color = Color::Rgb(14, 10, 2);
        const BAR_BG: Color = Color::Rgb(28, 19, 3);
        const AMBER: Color = Color::Rgb(255, 176, 0);
        const BRIGHT: Color = Color::Rgb(255, 214, 102);
        const DIM: Color = Color::Rgb(150, 96, 0);
        const ORANGE: Color = Color::Rgb(255, 112, 24);
        const GOLD: Color = Color::Rgb(230, 148, 0);

        Self {
            base: Style::new().fg(AMBER).bg(BG),
            top_bar: Style::new().fg(AMBER).bg(BAR_BG),
            top_bar_title: Style::new()
                .fg(BRIGHT)
                .bg(BAR_BG)
                .add_modifier(Modifier::BOLD),
            status_bar: Style::new().fg(AMBER).bg(BAR_BG),

            sidebar_toggle_collapsed: Style::new()
                .fg(BG)
                .bg(AMBER)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new().fg(BRIGHT).add_modifier(Modifier::BOLD),
            theme_badge: Style::new()
                .fg(BG)
                .bg(GOLD)
                .add_modifier(Modifier::BOLD),
            env_badge_active: Style::new()
                .fg(BG)
                .bg(BRIGHT)
                .add_modifier(Modifier::BOLD),
            env_badge_none: Style::new().fg(DIM).bg(BAR_BG),

            panel_focused: Style::new().fg(BRIGHT),
            panel_unfocused: Style::new().fg(DIM),
            panel_editing: Style::new().fg(ORANGE),
            pane_separator: Style::new().fg(DIM),
            pane_separator_dragging: Style::new().fg(ORANGE).add_modifier(Modifier::BOLD),

            collection_header: Style::new().fg(BRIGHT).add_modifier(Modifier::BOLD),
            collection_header_selected: Style::new()
                .bg(AMBER)
                .fg(BG)
                .add_modifier(Modifier::BOLD),
            file_divider: Style::new().fg(DIM).add_modifier(Modifier::ITALIC),
            row_selected: Style::new()
                .bg(AMBER)
                .fg(BG)
                .add_modifier(Modifier::BOLD),
            kv_selected_bg: Style::new().bg(Color::Rgb(56, 38, 4)),
            kv_marker_selected: Style::new().fg(BRIGHT),
            kv_marker_unselected: Style::new().fg(DIM),
            kv_key: Style::new().fg(BRIGHT),
            dirty_marker: Style::new().fg(ORANGE).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(DIM),
            error: Style::new().fg(ORANGE),
            error_bold: Style::new().fg(ORANGE).add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(BG)
                .bg(AMBER)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(DIM),

            send_idle: Style::new()
                .fg(BG)
                .bg(AMBER)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(BG)
                .bg(BRIGHT)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(BG)
                .bg(BRIGHT)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(BG)
                .bg(BRIGHT)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(BG)
                .bg(BRIGHT)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(BRIGHT).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(BG)
                .bg(ORANGE)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(BRIGHT),
            syn_string: Style::new().fg(AMBER),
            syn_number: Style::new().fg(GOLD).add_modifier(Modifier::BOLD),
            syn_bool_null: Style::new().fg(ORANGE),
            syn_keyword: Style::new().fg(BRIGHT).add_modifier(Modifier::BOLD),
            syn_comment: Style::new().fg(DIM).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(DIM),
            indent_guide: Style::new().fg(Color::Rgb(84, 54, 0)),
            indent_guide_active: Style::new().fg(GOLD),
            bracket_match: Style::new()
                .fg(BG)
                .bg(GOLD)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(BRIGHT).bg(Color::Rgb(76, 52, 6)),
            cursor_secondary: Style::new()
                .fg(BG)
                .bg(AMBER)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(BRIGHT).add_modifier(Modifier::BOLD),
            env_active: Style::new().fg(BRIGHT).add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(ORANGE),
            line_num_active: Style::new().fg(BRIGHT),
            line_num_inactive: Style::new().fg(DIM),
            scrollbar_track: Style::new().fg(DIM).bg(BG),
            scrollbar_thumb: Style::new().fg(AMBER).bg(BG),
            scrollbar_thumb_active: Style::new().fg(BRIGHT).bg(BG),

            method_get: BRIGHT,
            method_post: AMBER,
            method_put: GOLD,
            method_patch: Color::Rgb(255, 196, 64),
            method_delete: ORANGE,
            method_other: AMBER,

            status_2xx: BRIGHT,
            status_3xx: AMBER,
            status_4xx: GOLD,
            status_5xx: ORANGE,
        }
    }

    /// Official Dracula color palette.
    pub(super) const fn dracula_theme() -> Self {
        const BG: Color = Color::Rgb(40, 42, 54);
        const CURRENT: Color = Color::Rgb(68, 71, 90);
        const BAR_BG: Color = Color::Rgb(33, 34, 44);
        const FG: Color = Color::Rgb(248, 248, 242);
        const COMMENT: Color = Color::Rgb(98, 114, 164);
        const CYAN: Color = Color::Rgb(139, 233, 253);
        const GREEN: Color = Color::Rgb(80, 250, 123);
        const ORANGE: Color = Color::Rgb(255, 184, 108);
        const PINK: Color = Color::Rgb(255, 121, 198);
        const PURPLE: Color = Color::Rgb(189, 147, 249);
        const RED: Color = Color::Rgb(255, 85, 85);
        const YELLOW: Color = Color::Rgb(241, 250, 140);

        Self {
            base: Style::new().fg(FG).bg(BG),
            top_bar: Style::new().fg(FG).bg(BAR_BG),
            top_bar_title: Style::new()
                .fg(FG)
                .bg(BAR_BG)
                .add_modifier(Modifier::BOLD),
            status_bar: Style::new().fg(FG).bg(BAR_BG),

            sidebar_toggle_collapsed: Style::new()
                .fg(BG)
                .bg(PURPLE)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new().fg(PURPLE).add_modifier(Modifier::BOLD),
            theme_badge: Style::new()
                .fg(BG)
                .bg(PINK)
                .add_modifier(Modifier::BOLD),
            env_badge_active: Style::new()
                .fg(BG)
                .bg(GREEN)
                .add_modifier(Modifier::BOLD),
            env_badge_none: Style::new().fg(COMMENT).bg(BAR_BG),

            panel_focused: Style::new().fg(PURPLE),
            panel_unfocused: Style::new().fg(COMMENT),
            panel_editing: Style::new().fg(YELLOW),
            pane_separator: Style::new().fg(COMMENT),
            pane_separator_dragging: Style::new().fg(YELLOW).add_modifier(Modifier::BOLD),

            collection_header: Style::new().fg(PINK).add_modifier(Modifier::BOLD),
            collection_header_selected: Style::new()
                .bg(CURRENT)
                .fg(FG)
                .add_modifier(Modifier::BOLD),
            file_divider: Style::new().fg(COMMENT).add_modifier(Modifier::ITALIC),
            row_selected: Style::new()
                .bg(CURRENT)
                .fg(FG)
                .add_modifier(Modifier::BOLD),
            kv_selected_bg: Style::new().bg(CURRENT),
            kv_marker_selected: Style::new().fg(YELLOW),
            kv_marker_unselected: Style::new().fg(COMMENT),
            kv_key: Style::new().fg(CYAN),
            dirty_marker: Style::new().fg(ORANGE).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(COMMENT),
            error: Style::new().fg(RED),
            error_bold: Style::new().fg(RED).add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(BG)
                .bg(PURPLE)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(COMMENT),

            send_idle: Style::new()
                .fg(BG)
                .bg(CYAN)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(BG)
                .bg(YELLOW)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(BG)
                .bg(ORANGE)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(BG)
                .bg(YELLOW)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(BG)
                .bg(YELLOW)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(YELLOW).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(FG)
                .bg(RED)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(CYAN),
            syn_string: Style::new().fg(YELLOW),
            syn_number: Style::new().fg(PURPLE),
            syn_bool_null: Style::new().fg(PURPLE),
            syn_keyword: Style::new().fg(PINK),
            syn_comment: Style::new().fg(COMMENT).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(FG),
            indent_guide: Style::new().fg(CURRENT),
            indent_guide_active: Style::new().fg(COMMENT),
            bracket_match: Style::new()
                .fg(YELLOW)
                .bg(CURRENT)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(FG).bg(CURRENT),
            cursor_secondary: Style::new()
                .fg(BG)
                .bg(CYAN)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(CYAN),
            env_active: Style::new().fg(GREEN).add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(ORANGE),
            line_num_active: Style::new().fg(YELLOW),
            line_num_inactive: Style::new().fg(COMMENT),
            scrollbar_track: Style::new().fg(COMMENT).bg(BG),
            scrollbar_thumb: Style::new().fg(PURPLE).bg(BG),
            scrollbar_thumb_active: Style::new().fg(YELLOW).bg(BG),

            method_get: GREEN,
            method_post: ORANGE,
            method_put: CYAN,
            method_patch: PINK,
            method_delete: RED,
            method_other: PURPLE,

            status_2xx: GREEN,
            status_3xx: CYAN,
            status_4xx: ORANGE,
            status_5xx: RED,
        }
    }
}
