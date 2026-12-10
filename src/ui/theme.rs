//! Color themes for the terminal UI.
//!
//! `Theme::Default` preserves the original terminal-native palette; `Theme::Norton`
//! reproduces classic Norton Commander 16-color DOS aesthetics (deep blue panels,
//! cyan selection bars and borders, bright yellow accents).

use std::fmt;

use ratatui::style::{Color, Modifier, Style};

/// Available TUI color themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Default,
    Norton,
    Borland,
    Amber,
    Dracula,
}

impl Theme {
    pub const ALL: [Theme; 5] = [
        Theme::Default,
        Theme::Norton,
        Theme::Borland,
        Theme::Amber,
        Theme::Dracula,
    ];

    /// Parse a theme name (case-insensitive).
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "norton" | "nc" => Ok(Self::Norton),
            "borland" | "turbo" | "turbo-pascal" | "tp" => Ok(Self::Borland),
            "amber" | "amber-crt" | "crt" => Ok(Self::Amber),
            "dracula" => Ok(Self::Dracula),
            other => Err(format!(
                "unknown theme '{other}'; expected one of: default, norton, borland, amber, dracula"
            )),
        }
    }

    /// Canonical name for display and CLI messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Norton => "norton",
            Self::Borland => "borland",
            Self::Amber => "amber",
            Self::Dracula => "dracula",
        }
    }

    /// Short description shown in the theme picker modal.
    pub fn description(self) -> &'static str {
        match self {
            Self::Default => "Terminal-native palette (default)",
            Self::Norton => "Classic Norton Commander blue & cyan",
            Self::Borland => "Borland Turbo Vision gray bars & blue",
            Self::Amber => "Monochrome P3 amber CRT phosphor",
            Self::Dracula => "Dracula dark purple, pink & cyan",
        }
    }

    /// Cycle to the next theme.
    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// Resolve the concrete [`ThemePalette`] for this theme.
    pub fn palette(self) -> ThemePalette {
        match self {
            Self::Default => ThemePalette::default_theme(),
            Self::Norton => ThemePalette::norton_theme(),
            Self::Borland => ThemePalette::borland_theme(),
            Self::Amber => ThemePalette::amber_theme(),
            Self::Dracula => ThemePalette::dracula_theme(),
        }
    }
}

impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Resolved styles for every UI element in `render`.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub base: Style,
    pub top_bar: Style,
    pub top_bar_title: Style,
    pub status_bar: Style,

    pub sidebar_toggle_collapsed: Style,
    pub sidebar_toggle_expanded: Style,
    pub theme_badge: Style,
    pub env_badge_active: Style,
    pub env_badge_none: Style,

    pub panel_focused: Style,
    pub panel_unfocused: Style,
    pub panel_editing: Style,
    pub pane_separator: Style,
    pub pane_separator_dragging: Style,

    pub collection_header: Style,
    pub collection_header_selected: Style,
    pub file_divider: Style,
    pub row_selected: Style,
    pub kv_selected_bg: Style,
    pub kv_marker_selected: Style,
    pub kv_marker_unselected: Style,
    pub kv_key: Style,
    pub dirty_marker: Style,

    pub muted: Style,
    pub error: Style,
    pub error_bold: Style,

    pub tab_active: Style,
    pub tab_inactive: Style,

    pub send_idle: Style,
    pub send_pending: Style,
    pub save_button: Style,
    pub edit_badge: Style,
    pub cursor: Style,

    pub var_valid: Style,
    pub var_invalid: Style,

    pub key_hint: Style,
    pub env_active: Style,
    pub secret_badge: Style,
    pub line_num_active: Style,
    pub line_num_inactive: Style,
    pub scrollbar_track: Style,
    pub scrollbar_thumb: Style,
    pub scrollbar_thumb_active: Style,

    method_get: Color,
    method_post: Color,
    method_put: Color,
    method_patch: Color,
    method_delete: Color,
    method_other: Color,

    status_2xx: Color,
    status_3xx: Color,
    status_4xx: Color,
    status_5xx: Color,
}

impl ThemePalette {
    pub fn method_color(&self, method: &str) -> Color {
        match method {
            "GET" => self.method_get,
            "POST" => self.method_post,
            "PUT" => self.method_put,
            "PATCH" => self.method_patch,
            "DELETE" => self.method_delete,
            _ => self.method_other,
        }
    }

    pub fn status_style(&self, status: u16) -> Style {
        let color = match status {
            200..=299 => self.status_2xx,
            300..=399 => self.status_3xx,
            400..=499 => self.status_4xx,
            _ => self.status_5xx,
        };
        Style::default().fg(color).bold()
    }

    const fn default_theme() -> Self {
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
    const fn norton_theme() -> Self {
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
    const fn borland_theme() -> Self {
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

    /// Monochrome P3 amber CRT phosphor palette.
    const fn amber_theme() -> Self {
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
    const fn dracula_theme() -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_theme_names_and_reject_unknown() {
        assert_eq!(Theme::parse("default"), Ok(Theme::Default));
        assert_eq!(Theme::parse("DEFAULT"), Ok(Theme::Default));
        assert_eq!(Theme::parse("norton"), Ok(Theme::Norton));
        assert_eq!(Theme::parse("NC"), Ok(Theme::Norton));
        assert_eq!(Theme::parse("borland"), Ok(Theme::Borland));
        assert_eq!(Theme::parse("turbo-pascal"), Ok(Theme::Borland));
        assert_eq!(Theme::parse("amber"), Ok(Theme::Amber));
        assert_eq!(Theme::parse("amber-crt"), Ok(Theme::Amber));
        assert_eq!(Theme::parse("dracula"), Ok(Theme::Dracula));
        assert!(Theme::parse("solarized").is_err());
    }

    #[test]
    fn theme_cycles_through_all_themes() {
        assert_eq!(Theme::Default.next(), Theme::Norton);
        assert_eq!(Theme::Norton.next(), Theme::Borland);
        assert_eq!(Theme::Borland.next(), Theme::Amber);
        assert_eq!(Theme::Amber.next(), Theme::Dracula);
        assert_eq!(Theme::Dracula.next(), Theme::Default);
    }

    #[test]
    fn norton_palette_uses_commander_blue_and_high_contrast_put() {
        let palette = Theme::Norton.palette();
        assert_eq!(palette.base.bg, Some(Color::Blue));
        assert_eq!(palette.top_bar.bg, Some(Color::Cyan));
        assert_eq!(palette.row_selected.bg, Some(Color::Cyan));
        assert_eq!(palette.row_selected.fg, Some(Color::Black));
        assert_ne!(palette.method_color("PUT"), Color::Blue);
    }
}
