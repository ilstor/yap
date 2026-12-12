//! Syntax highlighting, template placeholder layering, indent guides, and
//! bracket matching for the TUI editors and read-only views.

// Consumed by `ui::render` in Wave 3; suppress unused warnings until wired.
#![allow(dead_code, unused_imports)]

mod guides;
mod js;
mod json;

#[cfg(test)]
mod tests;

pub use guides::{IndentGuideInfo, compute_indent_guides, detect_indent_step};
pub use js::BlockState;

use ratatui::style::Style;
use ratatui::text::Span;

use crate::model::{BodyLang, Environment};
use crate::template::{self, VarStatus};

use super::theme::ThemePalette;

/// Language mode for syntax highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLang {
    Json,
    Js,
    Global,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TokenKind {
    Default,
    Key,
    String,
    Number,
    BoolNull,
    Keyword,
    Comment,
    Punct,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

/// Overlay controls applied on top of syntax + `{{var}}` highlighting in
/// [`style_editor_line`]. All column indices are 0-based char columns.
#[derive(Debug, Clone, Default)]
pub struct EditorLineOverlay<'a> {
    /// Selected half-open char-column ranges `[start_col, end_col)` on this line.
    pub selections: &'a [(usize, usize)],
    /// Primary cursor char column on this line (may equal `line.chars().count()`).
    pub cursor_col: Option<usize>,
    /// Secondary cursor char columns on this line (multi-cursor editing).
    pub secondary_cursors: &'a [usize],
    /// Indent guide columns `(col, is_active)` to draw as `│` in leading spaces.
    pub indent_guides: &'a [(usize, bool)],
    /// Char columns of matching brackets on this line.
    pub matching_brackets: &'a [usize],
    /// Horizontal scroll offset in char columns.
    pub scroll_x: usize,
    /// Viewport width in char columns (`0` disables right-edge clipping).
    pub width: usize,
}

/// Detect the syntax language for a request/response body from its declared
/// [`BodyLang`], optional `Content-Type` header, and leading content lines.
pub fn detect_body_lang(
    body_lang: BodyLang,
    content_type: Option<&str>,
    lines: &[String],
) -> SyntaxLang {
    if body_lang == BodyLang::Json {
        return SyntaxLang::Json;
    }
    if let Some(ct) = content_type
        && ct.to_ascii_lowercase().contains("json")
    {
        return SyntaxLang::Json;
    }
    if let Some(first) = lines.iter().map(|l| l.trim_start()).find(|l| !l.is_empty())
        && (first.starts_with('{') || first.starts_with('['))
    {
        return SyntaxLang::Json;
    }
    SyntaxLang::Plain
}

/// Compute the JS multi-line block comment [`BlockState`] entering `start_row`.
/// Returns [`BlockState::Normal`] immediately for `Json` and `Plain`.
pub fn block_state_before_row(
    lines: &[String],
    lang: SyntaxLang,
    start_row: usize,
) -> BlockState {
    match lang {
        SyntaxLang::Js => js::scan_block_state_before_row(lines, false, start_row),
        SyntaxLang::Global => js::scan_block_state_before_row(lines, true, start_row),
        SyntaxLang::Json | SyntaxLang::Plain => BlockState::Normal,
    }
}

/// Highlight a single line for read-only views (without editor overlays).
/// When `env` is `Some`, `{{var}}` placeholders are layered on top using
/// [`template::classify`].
pub fn highlight_line(
    line: &str,
    lang: SyntaxLang,
    block_state: &mut BlockState,
    env: Option<&Environment>,
    palette: &ThemePalette,
) -> Vec<Span<'static>> {
    let tokens = tokenize_line(line, lang, block_state);
    let mut styled_ranges = build_base_styled_ranges(line, &tokens, palette);
    if let Some(env) = env {
        styled_ranges = apply_template_overlay(line, styled_ranges, env, palette);
    }
    styled_ranges
        .into_iter()
        .filter(|(s, e, _)| s < e)
        .map(|(s, e, style)| Span::styled(line[s..e].to_string(), style))
        .collect()
}

/// Highlight and composite one editor line in exact layer order:
/// syntax -> `{{var}}` -> indent guides (`│`) -> matching brackets ->
/// selection -> secondary carets -> primary caret, sliced by `scroll_x` / `width`.
pub fn style_editor_line(
    line: &str,
    lang: SyntaxLang,
    block_state: &mut BlockState,
    env: &Environment,
    palette: &ThemePalette,
    overlay: &EditorLineOverlay<'_>,
) -> Vec<Span<'static>> {
    let tokens = tokenize_line(line, lang, block_state);
    let base_ranges = build_base_styled_ranges(line, &tokens, palette);
    let styled_ranges = apply_template_overlay(line, base_ranges, env, palette);

    let line_chars: Vec<char> = line.chars().collect();
    let char_len = line_chars.len();
    let char_styles = byte_ranges_to_char_styles(line, char_len, &styled_ranges);

    let max_sel_end = overlay
        .selections
        .iter()
        .map(|&(_, end)| end.min(char_len + 1))
        .max()
        .unwrap_or(0);
    let max_cursor_end = overlay.cursor_col.map_or(0, |c| c + 1);
    let max_sec_end = overlay
        .secondary_cursors
        .iter()
        .copied()
        .max()
        .map_or(0, |c| c + 1);
    let max_guide_end = overlay
        .indent_guides
        .iter()
        .map(|&(c, _)| c + 1)
        .max()
        .unwrap_or(0);

    let virtual_len = char_len
        .max(max_sel_end)
        .max(max_cursor_end)
        .max(max_sec_end)
        .max(max_guide_end);

    let vis_start = overlay.scroll_x;
    let vis_end = if overlay.width > 0 {
        vis_start.saturating_add(overlay.width).min(virtual_len)
    } else {
        virtual_len
    };
    if vis_start >= vis_end {
        return Vec::new();
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run_text = String::new();
    let mut run_style: Option<Style> = None;

    for col in vis_start..vis_end {
        let mut ch = line_chars.get(col).copied().unwrap_or(' ');
        let mut style = char_styles.get(col).copied().unwrap_or_default();

        if let Some(&(_, active)) = overlay.indent_guides.iter().find(|&&(c, _)| c == col)
            && (col >= char_len || ch == ' ')
        {
            ch = '│';
            style = if active {
                palette.indent_guide_active
            } else {
                palette.indent_guide
            };
        }

        if overlay.matching_brackets.contains(&col) {
            style = style.patch(palette.bracket_match);
        }

        if overlay
            .selections
            .iter()
            .any(|&(s, e)| col >= s && col < e.min(char_len + 1))
        {
            style = style.patch(palette.selection);
        }

        if overlay.secondary_cursors.contains(&col) {
            style = palette.cursor_secondary;
        }

        if overlay.cursor_col == Some(col) {
            style = palette.cursor;
        }

        match run_style {
            Some(prev) if prev == style => run_text.push(ch),
            Some(prev) => {
                spans.push(Span::styled(std::mem::take(&mut run_text), prev));
                run_text.push(ch);
                run_style = Some(style);
            }
            None => {
                run_text.push(ch);
                run_style = Some(style);
            }
        }
    }

    if let Some(style) = run_style
        && !run_text.is_empty()
    {
        spans.push(Span::styled(run_text, style));
    }

    spans
}

fn tokenize_line(line: &str, lang: SyntaxLang, block_state: &mut BlockState) -> Vec<Token> {
    match lang {
        SyntaxLang::Json => {
            *block_state = BlockState::Normal;
            json::tokenize_json_line(line)
        }
        SyntaxLang::Js => js::tokenize_js_line(line, block_state),
        SyntaxLang::Global => js::tokenize_global_line(line, block_state),
        SyntaxLang::Plain => {
            *block_state = BlockState::Normal;
            Vec::new()
        }
    }
}

fn style_for_kind(kind: TokenKind, palette: &ThemePalette) -> Style {
    match kind {
        TokenKind::Default => Style::default(),
        TokenKind::Key => palette.syn_key,
        TokenKind::String => palette.syn_string,
        TokenKind::Number => palette.syn_number,
        TokenKind::BoolNull => palette.syn_bool_null,
        TokenKind::Keyword => palette.syn_keyword,
        TokenKind::Comment => palette.syn_comment,
        TokenKind::Punct => palette.syn_punct,
    }
}

fn build_base_styled_ranges(
    line: &str,
    tokens: &[Token],
    palette: &ThemePalette,
) -> Vec<(usize, usize, Style)> {
    let mut ranges = Vec::new();
    let mut pos = 0;
    for tok in tokens {
        if tok.start > pos {
            ranges.push((pos, tok.start, Style::default()));
        }
        ranges.push((tok.start, tok.end, style_for_kind(tok.kind, palette)));
        pos = tok.end;
    }
    if pos < line.len() {
        ranges.push((pos, line.len(), Style::default()));
    }
    ranges
}

fn apply_template_overlay(
    line: &str,
    base_ranges: Vec<(usize, usize, Style)>,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<(usize, usize, Style)> {
    let mut vars: Vec<(usize, usize, Style)> = Vec::new();
    let mut offset = 0;
    while let Some(rel_start) = line[offset..].find("{{") {
        let start = offset + rel_start;
        let after_start = start + 2;
        let Some(rel_end) = line[after_start..].find("}}") else {
            break;
        };
        let raw = &line[after_start..after_start + rel_end];
        let end = after_start + rel_end + 2;
        let style = match template::classify(raw, env) {
            VarStatus::Valid => palette.var_valid,
            VarStatus::Unresolved | VarStatus::Invalid => palette.var_invalid,
        };
        vars.push((start, end, style));
        offset = end;
    }

    if vars.is_empty() {
        return base_ranges;
    }

    let mut out = Vec::with_capacity(base_ranges.len() + vars.len() * 2);
    let mut v_idx = 0;
    for (mut b_start, b_end, b_style) in base_ranges {
        while v_idx < vars.len() && vars[v_idx].1 <= b_start {
            v_idx += 1;
        }
        let mut scan = v_idx;
        while scan < vars.len() && vars[scan].0 < b_end {
            let (v_start, v_end, v_style) = vars[scan];
            if v_start > b_start {
                out.push((b_start, v_start.min(b_end), b_style));
            }
            let ov_start = b_start.max(v_start);
            let ov_end = b_end.min(v_end);
            if ov_start < ov_end {
                out.push((ov_start, ov_end, v_style));
            }
            b_start = ov_end;
            if v_end <= b_end {
                scan += 1;
                v_idx = scan;
            } else {
                break;
            }
        }
        if b_start < b_end {
            out.push((b_start, b_end, b_style));
        }
    }
    out
}

fn byte_ranges_to_char_styles(
    line: &str,
    char_len: usize,
    ranges: &[(usize, usize, Style)],
) -> Vec<Style> {
    let mut styles = vec![Style::default(); char_len];
    let mut r_idx = 0;
    for (col, (byte_idx, _)) in line.char_indices().enumerate() {
        while r_idx < ranges.len() && ranges[r_idx].1 <= byte_idx {
            r_idx += 1;
        }
        if let Some(&(s, e, style)) = ranges.get(r_idx)
            && byte_idx >= s
            && byte_idx < e
        {
            styles[col] = style;
        }
    }
    styles
}
