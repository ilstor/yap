//! Clipboard abstraction with OS backend (`arboard`), OSC 52 terminal fallback,
//! and an in-memory session buffer for headless terminals and deterministic tests.

#![allow(dead_code)]

use std::io::Write;

use base64::Engine as _;

/// Minimal text clipboard interface used by the editor and UI.
pub trait Clipboard {
    fn get_text(&mut self) -> Result<String, String>;
    fn set_text(&mut self, text: &str) -> Result<(), String>;
}

/// Encode `text` as an OSC 52 clipboard-write escape sequence (`ST`-terminated).
pub fn osc52_sequence(text: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    format!("\x1b]52;c;{encoded}\x1b\\")
}

/// System clipboard backed by `arboard` with OSC 52 + in-memory fallback.
///
/// When the OS clipboard is unavailable or `set_text` fails (common over SSH or
/// in headless terminals), `set_text` emits an OSC 52 escape sequence to stdout
/// and caches the text in a session-local buffer so in-app paste keeps working.
pub struct SystemClipboard {
    os: Option<arboard::Clipboard>,
    fallback: Option<String>,
}

impl SystemClipboard {
    pub fn new() -> Self {
        Self {
            os: arboard::Clipboard::new().ok(),
            fallback: None,
        }
    }

    #[cfg(test)]
    fn without_os() -> Self {
        Self {
            os: None,
            fallback: None,
        }
    }

    fn set_text_with_writer(&mut self, text: &str, writer: &mut impl Write) -> Result<(), String> {
        if let Some(os) = self.os.as_mut()
            && os.set_text(text).is_ok()
        {
            self.fallback = None;
            return Ok(());
        }

        self.fallback = Some(text.to_string());
        let seq = osc52_sequence(text);
        let _ = writer.write_all(seq.as_bytes());
        let _ = writer.flush();
        Ok(())
    }
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard for SystemClipboard {
    fn get_text(&mut self) -> Result<String, String> {
        if let Some(os) = self.os.as_mut()
            && let Ok(text) = os.get_text()
        {
            return Ok(text);
        }
        self.fallback
            .clone()
            .ok_or_else(|| "clipboard is empty or unavailable".to_string())
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        let mut stdout = std::io::stdout();
        self.set_text_with_writer(text, &mut stdout)
    }
}

/// Deterministic in-memory clipboard for unit tests (never touches OS clipboard).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MemoryClipboard {
    text: Option<String>,
}

impl MemoryClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
        }
    }
}

impl Clipboard for MemoryClipboard {
    fn get_text(&mut self) -> Result<String, String> {
        self.text
            .clone()
            .ok_or_else(|| "memory clipboard is empty".to_string())
    }

    fn set_text(&mut self, text: &str) -> Result<(), String> {
        self.text = Some(text.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc52_sequence_encodes_ascii_and_unicode() {
        assert_eq!(osc52_sequence("hello"), "\x1b]52;c;aGVsbG8=\x1b\\");
        assert_eq!(osc52_sequence(""), "\x1b]52;c;\x1b\\");
        assert_eq!(
            osc52_sequence("café\n🚀"),
            format!(
                "\x1b]52;c;{}\x1b\\",
                base64::engine::general_purpose::STANDARD.encode("café\n🚀".as_bytes())
            )
        );
    }

    #[test]
    fn memory_clipboard_stores_and_retrieves_text() {
        let mut cb = MemoryClipboard::new();
        assert!(cb.get_text().is_err());

        cb.set_text("first").unwrap();
        assert_eq!(cb.get_text().unwrap(), "first");

        cb.set_text("second\nline").unwrap();
        assert_eq!(cb.get_text().unwrap(), "second\nline");

        let mut seeded = MemoryClipboard::with_text("seeded");
        assert_eq!(seeded.get_text().unwrap(), "seeded");
    }

    #[test]
    fn system_clipboard_falls_back_to_osc52_and_session_buffer() {
        let mut cb = SystemClipboard::without_os();
        assert!(cb.get_text().is_err());

        let mut out = Vec::new();
        cb.set_text_with_writer("{\"ok\": true}", &mut out).unwrap();

        assert_eq!(
            String::from_utf8(out).unwrap(),
            osc52_sequence("{\"ok\": true}")
        );
        assert_eq!(cb.get_text().unwrap(), "{\"ok\": true}");
    }
}
