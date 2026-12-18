//! Declarative semantic palettes (`Default`, `Neon`, `Amber`, `Dracula`) and
//! the shared `ThemePalette` derivation builder.

use ratatui::style::{Color, Modifier, Style};

use super::ThemePalette;

/// Compact semantic color specification from which all 65 [`ThemePalette`]
/// tokens are derived consistently.
struct ThemeColors {
    bg: Option<Color>,
    bar_bg: Option<Color>,
    on_accent: Color,
    fg: Option<Color>,
    muted: Color,
    surface: Color,
    selection_bg: Color,
    invert_selected_row: bool,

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

const fn fg_or(fg: Option<Color>, fallback: Color) -> Color {
    match fg {
        Some(color) => color,
        None => fallback,
    }
}

impl ThemePalette {
    const fn from_colors(c: ThemeColors) -> Self {
        let text_fg = fg_or(c.fg, Color::White);
        let selected_row = if c.invert_selected_row {
            Style::new()
                .fg(c.on_accent)
                .bg(c.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new()
                .fg(text_fg)
                .bg(c.surface)
                .add_modifier(Modifier::BOLD)
        };

        Self {
            base: style_opt(c.fg, c.bg),
            top_bar: style_opt(c.fg, c.bar_bg),
            top_bar_title: style_opt(Some(if c.bg.is_some() { c.accent } else { text_fg }), c.bar_bg)
                .add_modifier(Modifier::BOLD),
            status_bar: style_opt(c.fg, c.bar_bg),

            sidebar_toggle_collapsed: Style::new()
                .fg(c.on_accent)
                .bg(c.accent)
                .add_modifier(Modifier::BOLD),
            sidebar_toggle_expanded: Style::new().fg(c.accent).add_modifier(Modifier::BOLD),
            theme_badge: if c.bg.is_some() {
                Style::new()
                    .fg(c.on_accent)
                    .bg(c.accent_alt)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(c.accent)
            },
            env_badge_active: Style::new()
                .fg(c.on_accent)
                .bg(c.success)
                .add_modifier(Modifier::BOLD),
            env_badge_none: style_opt(Some(c.muted), c.bar_bg),

            panel_focused: Style::new().fg(c.accent),
            panel_unfocused: Style::new().fg(c.muted),
            panel_editing: Style::new().fg(c.highlight),
            pane_separator: Style::new().fg(c.muted),
            pane_separator_dragging: Style::new()
                .fg(c.accent_alt)
                .add_modifier(Modifier::BOLD),

            collection_header: Style::new()
                .fg(if c.bg.is_some() { c.accent_alt } else { c.accent })
                .add_modifier(Modifier::BOLD),
            collection_header_selected: selected_row,
            file_divider: Style::new().fg(c.muted).add_modifier(Modifier::ITALIC),
            row_selected: selected_row,
            kv_selected_bg: Style::new().bg(c.surface),
            kv_marker_selected: Style::new().fg(c.highlight),
            kv_marker_unselected: Style::new().fg(c.muted),
            kv_key: Style::new().fg(c.cyan),
            dirty_marker: Style::new().fg(c.warning).add_modifier(Modifier::BOLD),

            muted: Style::new().fg(c.muted),
            error: Style::new().fg(c.error),
            error_bold: Style::new().fg(c.error).add_modifier(Modifier::BOLD),

            tab_active: Style::new()
                .fg(c.on_accent)
                .bg(c.accent)
                .add_modifier(Modifier::BOLD),
            tab_inactive: Style::new().fg(if c.bg.is_some() { c.muted } else { Color::Gray }),

            send_idle: Style::new()
                .fg(c.on_accent)
                .bg(c.cyan)
                .add_modifier(Modifier::BOLD),
            send_pending: Style::new()
                .fg(c.on_accent)
                .bg(c.highlight)
                .add_modifier(Modifier::BOLD),
            save_button: Style::new()
                .fg(c.on_accent)
                .bg(c.highlight)
                .add_modifier(Modifier::BOLD),
            edit_badge: Style::new()
                .fg(c.on_accent)
                .bg(c.highlight)
                .add_modifier(Modifier::BOLD),
            cursor: Style::new()
                .fg(c.on_accent)
                .bg(c.highlight)
                .add_modifier(Modifier::BOLD),

            var_valid: Style::new().fg(c.highlight).add_modifier(Modifier::BOLD),
            var_invalid: Style::new()
                .fg(text_fg)
                .bg(c.error)
                .add_modifier(Modifier::BOLD),

            syn_key: Style::new().fg(c.cyan),
            syn_string: Style::new().fg(c.string),
            syn_number: Style::new().fg(c.number),
            syn_bool_null: Style::new().fg(c.bool_null),
            syn_keyword: Style::new()
                .fg(c.accent_alt)
                .add_modifier(Modifier::BOLD),
            syn_comment: Style::new().fg(c.muted).add_modifier(Modifier::ITALIC),
            syn_punct: Style::new().fg(c.punct),
            indent_guide: Style::new().fg(c.guide),
            indent_guide_active: Style::new().fg(c.guide_active),
            bracket_match: Style::new()
                .fg(c.highlight)
                .bg(c.surface)
                .add_modifier(Modifier::BOLD),
            selection: Style::new().fg(text_fg).bg(c.selection_bg),
            cursor_secondary: Style::new()
                .fg(c.on_accent)
                .bg(c.accent_alt)
                .add_modifier(Modifier::BOLD),

            key_hint: Style::new().fg(c.cyan).add_modifier(Modifier::BOLD),
            env_active: Style::new().fg(c.success).add_modifier(Modifier::BOLD),
            secret_badge: Style::new().fg(c.warning),
            line_num_active: Style::new().fg(c.highlight),
            line_num_inactive: Style::new().fg(c.muted),
            scrollbar_track: style_opt(Some(c.guide), c.bg),
            scrollbar_thumb: style_opt(Some(c.accent), c.bg),
            scrollbar_thumb_active: style_opt(Some(c.highlight), c.bg),

            method_get: c.success,
            method_post: c.highlight,
            method_put: c.cyan,
            method_patch: c.accent_alt,
            method_delete: c.error,
            method_other: c.bool_null,

            status_2xx: c.success,
            status_3xx: c.cyan,
            status_4xx: c.warning,
            status_5xx: c.error,
        }
    }

    pub(super) const fn default_theme() -> Self {
        Self::from_colors(ThemeColors {
            bg: None,
            bar_bg: None,
            on_accent: Color::Black,
            fg: None,
            muted: Color::DarkGray,
            surface: Color::DarkGray,
            selection_bg: Color::Blue,
            invert_selected_row: false,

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
        })
    }

    /// High-contrast electric neon palette on a deep midnight void background.
    pub(super) const fn neon_theme() -> Self {
        const BG: Color = Color::Rgb(11, 13, 24);
        const FG: Color = Color::Rgb(236, 242, 255);
        const CYAN: Color = Color::Rgb(0, 245, 255);
        const MAGENTA: Color = Color::Rgb(255, 42, 164);
        const LIME: Color = Color::Rgb(57, 255, 136);
        const ORANGE: Color = Color::Rgb(255, 136, 0);

        Self::from_colors(ThemeColors {
            bg: Some(BG),
            bar_bg: Some(Color::Rgb(18, 22, 40)),
            on_accent: BG,
            fg: Some(FG),
            muted: Color::Rgb(106, 118, 162),
            surface: Color::Rgb(30, 36, 66),
            selection_bg: Color::Rgb(52, 40, 104),
            invert_selected_row: false,

            accent: CYAN,
            accent_alt: MAGENTA,
            cyan: CYAN,
            highlight: Color::Rgb(255, 230, 0),
            success: LIME,
            warning: ORANGE,
            error: Color::Rgb(255, 56, 96),

            string: LIME,
            number: ORANGE,
            bool_null: Color::Rgb(179, 107, 255),
            punct: FG,
            guide: Color::Rgb(34, 42, 74),
            guide_active: Color::Rgb(0, 180, 216),
        })
    }

    /// Monochrome P3 amber CRT phosphor palette.
    pub(super) const fn amber_theme() -> Self {
        const BG: Color = Color::Rgb(14, 10, 2);
        const AMBER: Color = Color::Rgb(255, 176, 0);
        const BRIGHT: Color = Color::Rgb(255, 214, 102);
        const DIM: Color = Color::Rgb(150, 96, 0);
        const GOLD: Color = Color::Rgb(230, 148, 0);
        const ORANGE: Color = Color::Rgb(255, 112, 24);

        Self::from_colors(ThemeColors {
            bg: Some(BG),
            bar_bg: Some(Color::Rgb(28, 19, 3)),
            on_accent: BG,
            fg: Some(AMBER),
            muted: DIM,
            surface: Color::Rgb(56, 38, 4),
            selection_bg: Color::Rgb(76, 52, 6),
            invert_selected_row: true,

            accent: AMBER,
            accent_alt: GOLD,
            cyan: BRIGHT,
            highlight: BRIGHT,
            success: BRIGHT,
            warning: GOLD,
            error: ORANGE,

            string: AMBER,
            number: GOLD,
            bool_null: ORANGE,
            punct: DIM,
            guide: Color::Rgb(84, 54, 0),
            guide_active: GOLD,
        })
    }

    /// Official Dracula color palette.
    pub(super) const fn dracula_theme() -> Self {
        const BG: Color = Color::Rgb(40, 42, 54);
        const CURRENT: Color = Color::Rgb(68, 71, 90);
        const FG: Color = Color::Rgb(248, 248, 242);
        const COMMENT: Color = Color::Rgb(98, 114, 164);
        const PURPLE: Color = Color::Rgb(189, 147, 249);
        const YELLOW: Color = Color::Rgb(241, 250, 140);

        Self::from_colors(ThemeColors {
            bg: Some(BG),
            bar_bg: Some(Color::Rgb(33, 34, 44)),
            on_accent: BG,
            fg: Some(FG),
            muted: COMMENT,
            surface: CURRENT,
            selection_bg: Color::Rgb(84, 88, 114),
            invert_selected_row: false,

            accent: PURPLE,
            accent_alt: Color::Rgb(255, 121, 198),
            cyan: Color::Rgb(139, 233, 253),
            highlight: YELLOW,
            success: Color::Rgb(80, 250, 123),
            warning: Color::Rgb(255, 184, 108),
            error: Color::Rgb(255, 85, 85),

            string: YELLOW,
            number: PURPLE,
            bool_null: PURPLE,
            punct: FG,
            guide: CURRENT,
            guide_active: COMMENT,
        })
    }
}
