//! Tolerant single-line JSON tokenizer for editor and preview highlighting.
//!
//! Designed for live editing: gracefully handles incomplete strings, missing
//! commas/braces, and Postman-style `{{variable}}` placeholders (both quoted
//! and unquoted).

use super::{Token, TokenKind};

/// Tokenize a single JSON line into sorted, non-overlapping byte-offset tokens.
pub(super) fn tokenize_json_line(line: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        if matches!(b, b'{' | b'}' | b'[' | b']' | b',' | b':') {
            tokens.push(Token {
                start: i,
                end: i + 1,
                kind: TokenKind::Punct,
            });
            i += 1;
            continue;
        }

        if b == b'"' {
            let end = scan_json_string(line, i);
            let closed = end > i + 1 && bytes[end - 1] == b'"';
            let kind = if closed && followed_by_colon(bytes, end) {
                TokenKind::Key
            } else {
                TokenKind::String
            };
            tokens.push(Token {
                start: i,
                end,
                kind,
            });
            i = end;
            continue;
        }

        // Preserve unquoted `{{var}}` atoms so numbers/booleans inside a
        // template name aren't mis-tokenized before template overlay runs.
        if bytes[i..].starts_with(b"{{") {
            if let Some(rel_end) = line[i + 2..].find("}}") {
                let end = i + 2 + rel_end + 2;
                tokens.push(Token {
                    start: i,
                    end,
                    kind: TokenKind::Default,
                });
                i = end;
            } else {
                i += 2;
            }
            continue;
        }

        if b.is_ascii_digit() || (b == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            let end = scan_json_number(bytes, i);
            tokens.push(Token {
                start: i,
                end,
                kind: TokenKind::Number,
            });
            i = end;
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
            {
                j += 1;
            }
            let word = &line[i..j];
            let kind = match word {
                "true" | "false" | "null" => TokenKind::BoolNull,
                _ => TokenKind::Default,
            };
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

        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }

    tokens
}

fn scan_json_string(line: &str, start: usize) -> usize {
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
        if bytes[j] == b'"' {
            return j + 1;
        }
        j += line[j..].chars().next().map_or(1, char::len_utf8);
    }
    len
}

fn followed_by_colon(bytes: &[u8], mut idx: usize) -> bool {
    while idx < bytes.len() && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    idx < bytes.len() && bytes[idx] == b':'
}

fn scan_json_number(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut j = start;
    if bytes[j] == b'-' {
        j += 1;
    }
    while j < len && bytes[j].is_ascii_digit() {
        j += 1;
    }
    if j < len && bytes[j] == b'.' {
        j += 1;
        while j < len && bytes[j].is_ascii_digit() {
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
        while j < len && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == digit_start {
            return exp_start;
        }
    }
    j
}
