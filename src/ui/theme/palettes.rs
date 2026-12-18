//! Fluent `const` theme builder and built-in palettes (`Default`, `Neon`, `Amber`, `Dracula`).

use ratatui::style::{Color, Modifier, Style};

use super::ThemePalette;

/// Fluent `const` builder that derives all 65 [`ThemePalette`] tokens from a
/// compact semantic base with cascading defaults.
///
/// For one-off tweaks that shouldn't bloat the builder, chain `ThemePalette::with_*`
/// overrides after [`ThemeBuilder::build`].
struct ThemeBuilder {
    bg: Option<Color>,
    bar_bg: Option<Color>,
    fg: Option<Color>,
    on_accent: Color,
    muted: Color,
    surface: Color,
    selection_bg: Color,

    accent: Color,
    accent_alt: Color,
    cyan: Color,
    highlight: Color,
    success: Color,
    warning: Color,
    error: Color,

    string: Color,
    number: Color,
    bool_null: Color,
    punct: Color,
    guide: Color,
    guide_active: Color,
}

impl ThemeBuilder {
    /// Start an opaque theme painted over explicit `bg` and `fg` colors.
    const fn from_base(bg: Color, fg: Color) -> Self {
        Self {
            bg: Some(bg),
            bar_bg: Some(bg),
            fg: Some(fg),
            on_accent: bg,
            muted: Color::DarkGray,
            surface: bg,
            selection_bg: bg,

            accent: fg,
            accent_alt: fg,
            cyan: fg,
            highlight: fg,
            success: fg,
            warning: fg,
            error: fg,

            string: fg,
            number: fg,
            bool_null: fg,
            punct: fg,
            guide: bg,
            guide_active: Color::DarkGray,
        }
    }

    /// Start a terminal-native theme that inherits the terminal's background and foreground.
    const fn transparent() -> Self {
        Self {
            bg: None,
            bar_bg: None,
            fg: None,
            on_accent: Color::Black,
            muted: Color::DarkGray,
            surface: Color::DarkGray,
            selection_bg: Color::Blue,

            accent: Color::Cyan,
            accent_alt: Color::Magenta,
            cyan: Color::Cyan,
            highlight: Color::Yellow,
            success: Color::Green,
            warning: Color::Yellow,
            error: Color::Red,

            string: Color::Green,
            number: Color::Yellow,
            bool_null: Color::Magenta,
            punct: Color::Gray,
            guide: Color::DarkGray,
            guide_active: Color::Gray,
        }
    }

    const fn bar_bg(mut self, color: Color) -> Self {
        self.bar_bg = Some(color);
        self
    }

    const fn muted(mut self, color: Color) -> Self {
        self.muted = color;
        self.guide_active = color;
        self
    }

    const fn surface(mut self, color: Color) -> Self {
        self.surface = color;
        self.selection_bg = color;
        self.guide = color;
        self
    }

    const fn selection_bg(mut self, color: Color) -> Self {
        self.selection_bg = color;
        self
    }

    const fn accent(mut self, color: Color) -> Self {
        self.accent = color;
        self.cyan = color;
        self
    }

    const fn accent_alt(mut self, color: Color) -> Self {
        self.accent_alt = color;
        self.bool_null = color;
        self
    }

    const fn cyan(mut self, color: Color) -> Self {
        self.cyan = color;
        self
    }

    const fn highlight(mut self, color: Color) -> Self {
        self.highlight = color;
        self
    }

    const fn success(mut self, color: Color) -> Self {
        self.success = color;
        self.string = color;
        self
    }

    const fn warning(mut self, color: Color) -> Self {
        self.warning = color;
        self.number = color;
        self
    }

    const fn error(mut self, color: Color) -> Self {
        self.error = color;
        self
    }

    const fn strings(mut self, color: Color) -> Self {
        self.string = color;
        self
    }

    const fn numbers(mut self, color: Color) -> Self {
        self.number = color;
        self
    }

    const fn bool_null(mut self, color: Color) -> Self {
        self.bool_null = color;
        self
    }

    const fn punct(mut self, color: Color) -> Self {
        self.punct = color;
        self
    }

    const fn guides(mut self, inactive: Color, active: Color) -> Self {
        self.guide = inactive;
        self.guide_active = active;
        self
    }

    const fn build(self) -> ThemePalette {
        let text_fg = match self.fg {
            Some(color) => color,
            None => Color::White,
        };
        let selected_row = Style::new()
            .fg(text_fg)
            .bg(self.surface)
            .add_modifier(Modifier::BOLD);

        ThemePalette {
            base: style_opt(self.fg, self.bg),
            top_bar: style_opt(self.fg, self.bar_bg),
            top_bar_title: style_opt(Some(self.accent), self.bar_bg).add_modifier(Modifier::BOLD),
            status_bar: style_opt(self.fg, self.bar_bg),

            sidebar_toggle_collapsed: Style::new()
                .fg(self.on_accent)
                .bg(self.accent)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new().fg(self.accent).add_modifier(Modifier::BOLD),
            theme_badge: Style::new()
                .fg(self.on_accent)
                .bg(self.accent_alt)
                .add_modifier(Modifier::BOLD),
            env_badge_active: Style::new()
                .fg(self.on_accent)
                .bg(self.success)
                .add_modifier(Modifier::BOLD),
            env_badge_none: style_opt(Some(self.muted), self.bar_bg),

            panel_focused: Style::new().fg(self.accent),
            panel_unfocused: Style::new().fg(self.muted),
            panel_editing: Style::new().fg(self.highlight),
            pane_separator: Style::new().fg(self.muted),
            pane_separator_dragging: Style::new()
                .fg(self.accent_alt)
                .add_modifier(Modifier::BOLD),

            collection_header: Style::new()
                .fg(self.accent_alt)
                .add_modifier(Modifier::BOLD),
            collection_header_selected: selected_row,
            file_divider: Style::new().fg(self.muted).add_modifier(Modifier::ITALIC),
            row_selected: selected_row,
            kv_selected_bg: Style::new().bg(self.surface),
            kv_marker_selected: Style::new().fg(self.highlight),
            kv_marker_unselected: Style::new().fg(self.muted),
            kv_key: Style::new().fg(self.cyan),
            dirty_marker: Style::new().fg(self.warning).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(self.muted),
            error: Style::new().fg(self.error),
            error_bold: Style::new().fg(self.error).add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(self.on_accent)
                .bg(self.accent)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(self.muted),

            send_idle: Style::new()
                .fg(self.on_accent)
                .bg(self.cyan)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(self.on_accent)
                .bg(self.highlight)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(self.on_accent)
                .bg(self.highlight)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(self.on_accent)
                .bg(self.highlight)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(self.on_accent)
                .bg(self.highlight)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(self.highlight).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(text_fg)
                .bg(self.error)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(self.cyan),
            syn_string: Style::new().fg(self.string),
            syn_number: Style::new().fg(self.number),
            syn_bool_null: Style::new().fg(self.bool_null),
            syn_keyword: Style::new()
                .fg(self.accent_alt)
                .add_modifier(Modifier::BOLD),
            syn_comment: Style::new().fg(self.muted).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(self.punct),
            indent_guide: Style::new().fg(self.guide),
            indent_guide_active: Style::new().fg(self.guide_active),
            bracket_match: Style::new()
                .fg(self.highlight)
                .bg(self.surface)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(text_fg).bg(self.selection_bg),
            cursor_secondary: Style::new()
                .fg(self.on_accent)
                .bg(self.accent_alt)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(self.cyan).add_modifier(Modifier::BOLD),
            env_active: Style::new().fg(self.success).add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(self.warning),
            line_num_active: Style::new().fg(self.highlight),
            line_num_inactive: Style::new().fg(self.muted),
            scrollbar_track: style_opt(Some(self.guide), self.bg),
            scrollbar_thumb: style_opt(Some(self.accent), self.bg),
            scrollbar_thumb_active: style_opt(Some(self.highlight), self.bg),

            method_get: self.success,
            method_post: self.highlight,
            method_put: self.cyan,
            method_patch: self.accent_alt,
            method_delete: self.error,
            method_other: self.bool_null,

            status_2xx: self.success,
            status_3xx: self.cyan,
            status_4xx: self.warning,
            status_5xx: self.error,
        }
    }
}

const fn style_opt(fg: Option<Color>, bg: Option<Color>) -> Style {
    let mut style = Style::new();
    if let Some(color) = fg {
        style = style.fg(color);
    }
    if let Some(color) = bg {
        style = style.bg(color);
    }
    style
}

impl ThemePalette {
    const fn with_top_bar_title(mut self, style: Style) -> Self {
        self.top_bar_title = style;
        self
    }

    const fn with_theme_badge(mut self, style: Style) -> Self {
        self.theme_badge = style;
        self
    }

    const fn with_collection_header(mut self, style: Style) -> Self {
        self.collection_header = style;
        self
    }

    const fn with_tab_inactive(mut self, style: Style) -> Self {
        self.tab_inactive = style;
        self
    }

    const fn with_selected_row(mut self, style: Style) -> Self {
        self.row_selected = style;
        self.collection_header_selected = style;
        self
    }

    pub(super) const fn default_theme() -> Self {
        ThemeBuilder::transparent()
            .surface(Color::DarkGray)
            .selection_bg(Color::Blue)
            .muted(Color::DarkGray)
            .accent(Color::Cyan)
            .accent_alt(Color::Magenta)
            .highlight(Color::Yellow)
            .success(Color::Green)
            .warning(Color::Yellow)
            .error(Color::Red)
            .punct(Color::Gray)
            .guides(Color::DarkGray, Color::Gray)
            .build()
            .with_top_bar_title(Style::new().fg(Color::White).add_modifier(Modifier::BOLD))
            .with_theme_badge(Style::new().fg(Color::Cyan))
            .with_collection_header(Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD))
            .with_tab_inactive(Style::new().fg(Color::Gray))
    }

    /// High-contrast electric neon palette on a deep midnight void background.
    pub(super) const fn neon_theme() -> Self {
        ThemeBuilder::from_base(Color::Rgb(11, 13, 24), Color::Rgb(236, 242, 255))
            .bar_bg(Color::Rgb(18, 22, 40))
            .surface(Color::Rgb(30, 36, 66))
            .selection_bg(Color::Rgb(52, 40, 104))
            .muted(Color::Rgb(106, 118, 162))
            .accent(Color::Rgb(0, 245, 255))
            .accent_alt(Color::Rgb(255, 42, 164))
            .highlight(Color::Rgb(255, 230, 0))
            .success(Color::Rgb(57, 255, 136))
            .warning(Color::Rgb(255, 136, 0))
            .error(Color::Rgb(255, 56, 96))
            .bool_null(Color::Rgb(179, 107, 255))
            .guides(Color::Rgb(34, 42, 74), Color::Rgb(0, 180, 216))
            .build()
    }

    /// Monochrome P3 amber CRT phosphor palette.
    pub(super) const fn amber_theme() -> Self {
        const BG: Color = Color::Rgb(14, 10, 2);
        const AMBER: Color = Color::Rgb(255, 176, 0);
        const BRIGHT: Color = Color::Rgb(255, 214, 102);
        const DIM: Color = Color::Rgb(150, 96, 0);
        const GOLD: Color = Color::Rgb(230, 148, 0);
        const ORANGE: Color = Color::Rgb(255, 112, 24);

        ThemeBuilder::from_base(BG, AMBER)
            .bar_bg(Color::Rgb(28, 19, 3))
            .surface(Color::Rgb(56, 38, 4))
            .selection_bg(Color::Rgb(76, 52, 6))
            .muted(DIM)
            .accent(AMBER)
            .accent_alt(GOLD)
            .cyan(BRIGHT)
            .highlight(BRIGHT)
            .success(BRIGHT)
            .warning(GOLD)
            .error(ORANGE)
            .strings(AMBER)
            .bool_null(ORANGE)
            .punct(DIM)
            .guides(Color::Rgb(84, 54, 0), GOLD)
            .build()
            .with_selected_row(Style::new().fg(BG).bg(AMBER).add_modifier(Modifier::BOLD))
    }

    /// Official Dracula color palette.
    pub(super) const fn dracula_theme() -> Self {
        const PURPLE: Color = Color::Rgb(189, 147, 249);
        const YELLOW: Color = Color::Rgb(241, 250, 140);

        ThemeBuilder::from_base(Color::Rgb(40, 42, 54), Color::Rgb(248, 248, 242))
            .bar_bg(Color::Rgb(33, 34, 44))
            .surface(Color::Rgb(68, 71, 90))
            .selection_bg(Color::Rgb(84, 88, 114))
            .muted(Color::Rgb(98, 114, 164))
            .accent(PURPLE)
            .accent_alt(Color::Rgb(255, 121, 198))
            .cyan(Color::Rgb(139, 233, 253))
            .highlight(YELLOW)
            .success(Color::Rgb(80, 250, 123))
            .warning(Color::Rgb(255, 184, 108))
            .error(Color::Rgb(255, 85, 85))
            .strings(YELLOW)
            .numbers(PURPLE)
            .bool_null(PURPLE)
            .build()
    }
}
