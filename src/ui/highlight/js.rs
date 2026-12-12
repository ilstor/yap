//! Tolerant JavaScript and `.http` Global setup line tokenizer.
//!
//! Tracks multi-line `/* ... */` block comment state via [`BlockState`] so
//! viewport highlighting can compute initial state in one fast byte scan and
//! tokenize only visible rows.

use super::{Token, TokenKind};

/// Multi-line comment state carried between consecutive lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlockState {
    #[default]
    Normal,
    InBlockComment,
}

/// Tokenize one JavaScript line, updating `state` for `/* ... */` comments.
pub(super) fn tokenize_js_line(line: &str, state: &mut BlockState) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    if *state == BlockState::InBlockComment {
        if let Some(rel_end) = line.find("*/") {
            let end = rel_end + 2;
            tokens.push(Token {
                start: 0,
                end,
                kind: TokenKind::Comment,
            });
            *state = BlockState::Normal;
            i = end;
        } else {
            if len > 0 {
                tokens.push(Token {
                    start: 0,
                    end: len,
                    kind: TokenKind::Comment,
                });
            }
            return tokens;
        }
    }

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        if bytes[i..].starts_with(b"//") {
            tokens.push(Token {
                start: i,
                end: len,
                kind: TokenKind::Comment,
            });
            break;
        }

        if bytes[i..].starts_with(b"/*") {
            if let Some(rel_end) = line[i + 2..].find("*/") {
                let end = i + 2 + rel_end + 2;
                tokens.push(Token {
                    start: i,
                    end,
                    kind: TokenKind::Comment,
                });
                i = end;
            } else {
                tokens.push(Token {
                    start: i,
                    end: len,
                    kind: TokenKind::Comment,
                });
                *state = BlockState::InBlockComment;
                break;
            }
            continue;
        }

        if matches!(b, b'"' | b'\'' | b'`') {
            let end = scan_js_string(line, i, b);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::String,
            });
            i = end;
            continue;
        }

        if b.is_ascii_digit() {
            let end = scan_js_number(bytes, i);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Number,
            });
            i = end;
            continue;
        }

        if b.is_ascii_alphabetic() || matches!(b, b'_' | b'$') {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'$')) {
                j += 1;
            }
            let word = &line[i..j];
            let kind = classify_js_word(word);
            if kind != TokenKind::Default {
                tokens.push(Token {
                    start: i,
                    end: j,
                    kind,
                });
            }
            i = j;
            continue;
        }

        if is_js_punct(b) {
            tokens.push(Token {
                start: i,
                end: i + 1,
                kind: TokenKind::Punct,
            });
            i += 1;
            continue;
        }

        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }

    tokens
}

/// Tokenize one `.http` Global tab line: `@var = value` lines get key/punct
/// highlighting, while all other lines use the JS tokenizer.
pub(super) fn tokenize_global_line(line: &str, state: &mut BlockState) -> Vec<Token> {
    if *state == BlockState::Normal
        && let Some((key_start, key_end, eq_pos)) = parse_global_var_line(line)
    {
        let mut tokens = vec![Token {
            start: key_start,
            end: key_end,
            kind: TokenKind::Key,
        }];
        if let Some(eq) = eq_pos {
            tokens.push(Token {
                start: eq,
                end: eq + 1,
                kind: TokenKind::Punct,
            });
        }
        return tokens;
    }
    tokenize_js_line(line, state)
}

/// Fast byte scan for `/* ... */` state before `start_row` without allocating.
pub(super) fn scan_block_state_before_row(
    lines: &[String],
    is_global: bool,
    start_row: usize,
) -> BlockState {
    let mut state = BlockState::Normal;
    for line in lines.iter().take(start_row) {
        if state == BlockState::Normal
            && is_global
            && parse_global_var_line(line).is_some()
        {
            continue;
        }
        let bytes = line.as_bytes();
        let len = bytes.len();
        let mut i = 0;
        while i < len {
            if state == BlockState::InBlockComment {
                if let Some(rel_end) = line[i..].find("*/") {
                    state = BlockState::Normal;
                    i += rel_end + 2;
                } else {
                    break;
                }
            } else if bytes[i..].starts_with(b"//") {
                break;
            } else if bytes[i..].starts_with(b"/*") {
                state = BlockState::InBlockComment;
                i += 2;
            } else if matches!(bytes[i], b'"' | b'\'' | b'`') {
                i = scan_js_string(line, i, bytes[i]);
            } else {
                i += 1;
            }
        }
    }
    state
}

fn parse_global_var_line(line: &str) -> Option<(usize, usize, Option<usize>)> {
    let bytes = line.as_bytes();
    let mut ws = 0;
    while ws < bytes.len() && matches!(bytes[ws], b' ' | b'\t') {
        ws += 1;
    }
    if bytes.get(ws) != Some(&b'@') {
        return None;
    }
    let mut name_end = ws + 1;
    while name_end < bytes.len()
        && (bytes[name_end].is_ascii_alphanumeric()
            || matches!(bytes[name_end], b'_' | b'-' | b'.'))
    {
        name_end += 1;
    }
    if name_end == ws + 1 {
        return None;
    }
    let mut after = name_end;
    while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
        after += 1;
    }
    if bytes.get(after) == Some(&b'=') {
        Some((ws, name_end, Some(after)))
    } else if after == bytes.len() {
        Some((ws, name_end, None))
    } else {
        None
    }
}

fn scan_js_string(line: &str, start: usize, quote: u8) -> usize {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut j = start + 1;
    while j < len {
        if bytes[j] == b'\\' {
            j += 1;
            if j < len {
                j += line[j..].chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }
        if bytes[j] == quote {
            return j + 1;
        }
        j += line[j..].chars().next().map_or(1, char::len_utf8);
    }
    len
}

fn scan_js_number(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start;
    if bytes[j] == b'0' && j + 1 < len {
        match bytes[j + 1] {
            b'x' | b'X' => {
                j += 2;
                while j < len && (bytes[j].is_ascii_hexdigit() || bytes[j] == b'_') {
                    j += 1;
                }
                return j;
            }
            b'b' | b'B' => {
                j += 2;
                while j < len && matches!(bytes[j], b'0' | b'1' | b'_') {
                    j += 1;
                }
                return j;
            }
            b'o' | b'O' => {
                j += 2;
                while j < len && matches!(bytes[j], b'0'..=b'7' | b'_') {
                    j += 1;
                }
                return j;
            }
            _ => {}
        }
    }
    while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
        j += 1;
    }
    if j + 1 < len && bytes[j] == b'.' && bytes[j + 1].is_ascii_digit() {
        j += 1;
        while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
            j += 1;
        }
    }
    if j < len && matches!(bytes[j], b'e' | b'E') {
        let exp_start = j;
        j += 1;
        if j < len && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let digit_start = j;
        while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
            j += 1;
        }
        if j == digit_start {
            return exp_start;
        }
    }
    if j < len && bytes[j] == b'n' {
        j += 1;
    }
    j
}

fn classify_js_word(word: &str) -> TokenKind {
    match word {
        "true" | "false" | "null" | "undefined" | "NaN" | "Infinity" => TokenKind::BoolNull,
        "async" | "await" | "as" | "break" | "case" | "catch" | "class" | "const" | "continue"
        | "debugger" | "default" | "delete" | "do" | "else" | "export" | "extends" | "finally"
        | "for" | "from" | "function" | "get" | "if" | "import" | "in" | "instanceof" | "let"
        | "new" | "of" | "return" | "set" | "static" | "super" | "switch" | "this" | "throw"
        | "try" | "typeof" | "var" | "void" | "while" | "with" | "yield" => TokenKind::Keyword,
        _ => TokenKind::Default,
    }
}

fn is_js_punct(b: u8) -> bool {
    matches!(
        b,
        b'{' | b'}'
            | b'['
            | b']'
            | b'('
            | b')'
            | b'.'
            | b','
            | b';'
            | b':'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'='
            | b'!'
            | b'<'
            | b'>'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'?'
    )
}
