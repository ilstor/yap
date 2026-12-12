//! Indent guides, active block scope detection, and matching bracket pairs.

/// Indent step and cursor-relative scope/bracket metadata for an editor buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndentGuideInfo {
    pub step: usize,
    pub active_guide_col: Option<usize>,
    pub active_range: Option<(usize, usize)>,
    pub matching_brackets: Option<((usize, usize), (usize, usize))>,
}

impl IndentGuideInfo {
    /// Return `(col, is_active)` for every indent guide column inside leading
    /// whitespace on `row`, bridging blank lines inside indented blocks.
    pub fn guide_columns_for_line(&self, lines: &[String], row: usize) -> Vec<(usize, bool)> {
        if row >= lines.len() || self.step == 0 {
            return Vec::new();
        }
        let line = &lines[row];
        let depth = if line.trim().is_empty() {
            bridged_blank_depth(lines, row, self.step)
        } else {
            leading_spaces(line)
        };
        if depth == 0 {
            return Vec::new();
        }

        let mut cols = Vec::new();
        let mut col = 0;
        while col < depth {
            let is_active = self.active_guide_col == Some(col)
                && self
                    .active_range
                    .is_some_and(|(start, end)| row >= start && row <= end);
            cols.push((col, is_active));
            col += self.step;
        }
        cols
    }
}

/// Detect whether indentation uses 4-space multiples or defaults to 2-space stops.
pub fn detect_indent_step(lines: &[String]) -> usize {
    let mut saw_four = false;
    for line in lines {
        let trimmed = line.trim_start_matches(' ');
        if trimmed.is_empty() || trimmed.starts_with('\t') || trimmed.starts_with('*') {
            continue;
        }
        let indent = line.len() - trimmed.len();
        if indent == 0 {
            continue;
        }
        if indent % 4 != 0 {
            return 2;
        }
        saw_four = true;
    }
    if saw_four { 4 } else { 2 }
}

/// Compute indent step, active `{...}` / `[...]` scope, and matching brackets
/// around `cursor` (`(row, char_col)`).
pub fn compute_indent_guides(
    lines: &[String],
    cursor: Option<(usize, usize)>,
) -> IndentGuideInfo {
    let step = detect_indent_step(lines);
    let Some((c_row, c_col)) = cursor else {
        return IndentGuideInfo {
            step,
            active_guide_col: None,
            active_range: None,
            matching_brackets: None,
        };
    };

    let target = target_bracket_pos(lines, c_row, c_col);
    let (pairs, unclosed) = scan_bracket_pairs(lines);

    let matching_brackets = target.and_then(|pos| {
        pairs
            .iter()
            .find(|p| p.open == pos || p.close == pos)
            .map(|p| (p.open, p.close))
    });

    // Find the innermost multi-line `{...}` or `[...]` scope enclosing `cursor`.
    let last_row = lines.len().saturating_sub(1);
    let mut best: Option<(usize, usize, usize, usize)> = None; // (open_row, open_col, close_row, open_indent)

    for p in &pairs {
        if !matches!(p.kind, '{' | '[') || p.close.0 <= p.open.0 {
            continue;
        }
        if cursor_in_span((c_row, c_col), p.open, p.close)
            && best.is_none_or(|b| (p.open.0, p.open.1) > (b.0, b.1))
        {
            best = Some((p.open.0, p.open.1, p.close.0, p.open_indent));
        }
    }

    for open in &unclosed {
        if !matches!(open.ch, '{' | '[') || last_row <= open.row {
            continue;
        }
        let eof_pos = (last_row, usize::MAX);
        if cursor_in_span((c_row, c_col), (open.row, open.col), eof_pos)
            && best.is_none_or(|b| (open.row, open.col) > (b.0, b.1))
        {
            best = Some((open.row, open.col, last_row, open.line_indent));
        }
    }

    let (active_guide_col, active_range) = match best {
        Some((start_row, _, end_row, open_indent)) => {
            (Some(open_indent), Some((start_row, end_row)))
        }
        None => (None, None),
    };

    IndentGuideInfo {
        step,
        active_guide_col,
        active_range,
        matching_brackets,
    }
}

struct BracketPair {
    kind: char,
    open: (usize, usize),
    close: (usize, usize),
    open_indent: usize,
}

struct OpenBracket {
    ch: char,
    row: usize,
    col: usize,
    line_indent: usize,
}

fn leading_spaces(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn bridged_blank_depth(lines: &[String], row: usize, step: usize) -> usize {
    let prev_eff = lines[..row]
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty())
        .map(|l| {
            let ws = leading_spaces(l);
            if l.trim_end().ends_with(['{', '[', '(']) {
                ws + step
            } else {
                ws
            }
        })
        .unwrap_or(0);

    let next_eff = lines[row + 1..]
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| {
            let ws = leading_spaces(l);
            if l.trim_start().starts_with(['}', ']', ')']) {
                ws + step
            } else {
                ws
            }
        })
        .unwrap_or(0);

    prev_eff.min(next_eff)
}

fn is_bracket(ch: char) -> bool {
    matches!(ch, '{' | '}' | '[' | ']' | '(' | ')')
}

fn matching_open(close: char) -> Option<char> {
    match close {
        '}' => Some('{'),
        ']' => Some('['),
        ')' => Some('('),
        _ => None,
    }
}

fn target_bracket_pos(lines: &[String], row: usize, col: usize) -> Option<(usize, usize)> {
    let line = lines.get(row)?;
    if let Some(ch) = line.chars().nth(col)
        && is_bracket(ch)
    {
        return Some((row, col));
    }
    if col > 0
        && let Some(ch) = line.chars().nth(col - 1)
        && is_bracket(ch)
    {
        return Some((row, col - 1));
    }
    None
}

fn cursor_in_span(cursor: (usize, usize), open: (usize, usize), close: (usize, usize)) -> bool {
    (cursor.0 > open.0 || (cursor.0 == open.0 && cursor.1 >= open.1))
        && (cursor.0 < close.0 || (cursor.0 == close.0 && cursor.1 <= close.1))
}

fn scan_bracket_pairs(lines: &[String]) -> (Vec<BracketPair>, Vec<OpenBracket>) {
    let mut stack: Vec<OpenBracket> = Vec::new();
    let mut pairs = Vec::new();
    let mut in_block_comment = false;

    for (row, line) in lines.iter().enumerate() {
        let indent = leading_spaces(line);
        let chars: Vec<char> = line.chars().collect();
        let len = chars.len();
        let mut col = 0;
        let mut quote: Option<char> = None;

        while col < len {
            let ch = chars[col];
            if in_block_comment {
                if ch == '*' && col + 1 < len && chars[col + 1] == '/' {
                    in_block_comment = false;
                    col += 2;
                } else {
                    col += 1;
                }
                continue;
            }

            if let Some(q) = quote {
                if ch == '\\' {
                    col += 2;
                } else if ch == q {
                    quote = None;
                    col += 1;
                } else {
                    col += 1;
                }
                continue;
            }

            if ch == '/' && col + 1 < len && chars[col + 1] == '/' {
                // Avoid treating `http://` or `https://` URLs as JS comments.
                if col == 0 || chars[col - 1] != ':' {
                    break;
                }
            }
            if ch == '/' && col + 1 < len && chars[col + 1] == '*' {
                in_block_comment = true;
                col += 2;
                continue;
            }

            if matches!(ch, '"' | '\'' | '`') {
                quote = Some(ch);
                col += 1;
                continue;
            }

            if matches!(ch, '{' | '[' | '(') {
                stack.push(OpenBracket {
                    ch,
                    row,
                    col,
                    line_indent: indent,
                });
            } else if let Some(expected) = matching_open(ch)
                && let Some(pos) = stack.iter().rposition(|b| b.ch == expected)
            {
                let open = stack.remove(pos);
                // Discard unclosed inner brackets above a matched outer pair.
                stack.truncate(pos);
                pairs.push(BracketPair {
                    kind: open.ch,
                    open: (open.row, open.col),
                    close: (row, col),
                    open_indent: open.line_indent,
                });
            }
            col += 1;
        }
    }

    (pairs, stack)
}
