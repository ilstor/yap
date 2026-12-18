//! Color themes for the terminal UI.
//!
//! `Theme::Default` preserves the original terminal-native palette, alongside
//! 24-bit RGB palettes (`Neon`, `Amber`, `Dracula`).

mod palettes;

use std::fmt;

use ratatui::style::{Color, Style};

/// Available TUI color themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    #[default]
    Default,
    Neon,
    Amber,
    Dracula,
}

impl Theme {
    pub const ALL: [Theme; 4] = [
        Theme::Default,
        Theme::Neon,
        Theme::Amber,
        Theme::Dracula,
    ];

    /// Parse a theme name (case-insensitive).
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "neon" => Ok(Self::Neon),
            "amber" | "amber-crt" | "crt" => Ok(Self::Amber),
            "dracula" => Ok(Self::Dracula),
            other => Err(format!(
                "unknown theme '{other}'; expected one of: default, neon, amber, dracula"
            )),
        }
    }

    /// Canonical name for display and CLI messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Neon => "neon",
            Self::Amber => "amber",
            Self::Dracula => "dracula",
        }
    }

    /// Short description shown in the theme picker modal.
    pub fn description(self) -> &'static str {
        match self {
            Self::Default => "Terminal-native palette (default)",
            Self::Neon => "Electric cyan, magenta & lime on midnight void",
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
            Self::Neon => ThemePalette::neon_theme(),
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

    pub syn_key: Style,
    pub syn_string: Style,
    pub syn_number: Style,
    pub syn_bool_null: Style,
    pub syn_keyword: Style,
    pub syn_comment: Style,
    pub syn_punct: Style,
    pub indent_guide: Style,
    pub indent_guide_active: Style,
    pub bracket_match: Style,
    pub selection: Style,
    pub cursor_secondary: Style,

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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_theme_names_and_reject_unknown() {
        assert_eq!(Theme::parse("default"), Ok(Theme::Default));
        assert_eq!(Theme::parse("DEFAULT"), Ok(Theme::Default));
        assert_eq!(Theme::parse("neon"), Ok(Theme::Neon));
        assert_eq!(Theme::parse("NEON"), Ok(Theme::Neon));
        assert_eq!(Theme::parse("amber"), Ok(Theme::Amber));
        assert_eq!(Theme::parse("amber-crt"), Ok(Theme::Amber));
        assert_eq!(Theme::parse("dracula"), Ok(Theme::Dracula));
        assert!(Theme::parse("norton").is_err());
        assert!(Theme::parse("borland").is_err());
        assert!(Theme::parse("solarized").is_err());
    }

    #[test]
    fn theme_cycles_through_all_themes() {
        assert_eq!(Theme::Default.next(), Theme::Neon);
        assert_eq!(Theme::Neon.next(), Theme::Amber);
        assert_eq!(Theme::Amber.next(), Theme::Dracula);
        assert_eq!(Theme::Dracula.next(), Theme::Default);
    }

    #[test]
    fn neon_palette_uses_midnight_void_and_distinct_selection_and_brackets() {
        let palette = Theme::Neon.palette();
        assert_eq!(palette.base.bg, Some(Color::Rgb(11, 13, 24)));
        assert_eq!(palette.top_bar.bg, Some(Color::Rgb(18, 22, 40)));
        assert_ne!(palette.selection.bg, palette.bracket_match.bg);
        assert_ne!(palette.cursor.bg, palette.cursor_secondary.bg);
    }
}
