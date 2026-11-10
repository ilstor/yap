//! History of executed requests: an append-only JSONL log.
//!
//! It is a debugging aid, not an archive, so bodies are truncated and the file
//! is rotated to the last `MAX_ENTRIES` responses on every write. A malformed
//! line is skipped rather than taking the whole log down with it.

use std::fs;

use crate::model::ResponseRecord;
use crate::store::{Store, StoreError, write_atomic};

pub const MAX_ENTRIES: usize = 200;
/// Bodies larger than this are cut in the log; the terminal still shows all of it.
pub const BODY_CAP: usize = 4_096;

pub fn append(store: &Store, record: &ResponseRecord) -> Result<(), StoreError> {
    let trimmed = ResponseRecord {
        body: truncate(&record.body, BODY_CAP),
        ..record.clone()
    };
    let path = store.history_path();
    let mut text = fs::read_to_string(&path).unwrap_or_default();
    let mut line = serde_json::to_string(&trimmed)
        .map_err(|e| StoreError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    line.push('\n');
    text.push_str(&line);

    // rotate: keep the newest MAX_ENTRIES lines
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() > MAX_ENTRIES {
        let kept = &lines[lines.len() - MAX_ENTRIES..];
        text = kept.join("\n");
        text.push('\n');
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomic(&path, text.as_bytes())
}

/// Newest first.
pub fn read(store: &Store, limit: usize) -> Result<Vec<ResponseRecord>, StoreError> {
    let path = store.history_path();
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&path)?;
    let mut out = Vec::new();
    for line in text.lines().rev() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<ResponseRecord>(line) {
            Ok(record) => {
                out.push(record);
                if out.len() >= limit {
                    break;
                }
            }
            Err(_) => continue,
        }
    }
    Ok(out)
}

pub fn clear(store: &Store) -> Result<(), StoreError> {
    let path = store.history_path();
    if path.is_file() {
        write_atomic(&path, b"")?;
    }
    Ok(())
}

/// Count of readable entries, for the "N entries" hint.
pub fn len(store: &Store) -> Result<usize, StoreError> {
    let path = store.history_path();
    if !path.is_file() {
        return Ok(0);
    }
    Ok(fs::read_to_string(path)?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count())
}

fn truncate(body: &str, cap: usize) -> String {
    if body.len() <= cap || body.is_empty() {
        return body.to_string();
    }
    let mut cut = cap;
    while cut > 0 && !body.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = String::with_capacity(cap + 32);
    out.push_str(&body[..cut]);
    let total = body.chars().count();
    out.push_str(&format!(
        "\n… ({} chars truncated)",
        total - body[..cut].chars().count()
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyKind;

    fn store() -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("yap-hist-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        (store, dir)
    }

    fn record(n: u16) -> ResponseRecord {
        ResponseRecord {
            timestamp: format!("2024-01-01T00:00:{n:02}Z"),
            request_ref: "demo/req".into(),
            method: "GET".into(),
            url: "https://example.com".into(),
            status: n,
            status_text: "OK".into(),
            elapsed_ms: 12,
            size_bytes: 5,
            headers: vec![],
            content_type: Some("text/plain".into()),
            body_kind: BodyKind::Text,
            body: "hello".into(),
            final_url: "https://example.com".into(),
        }
    }

    #[test]
    fn appends_and_reads_newest_first() {
        let (store, dir) = store();
        append(&store, &record(20)).unwrap();
        append(&store, &record(21)).unwrap();
        let entries = read(&store, 10).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].status, 21);
        assert_eq!(len(&store).unwrap(), 2);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn honours_the_limit() {
        let (store, dir) = store();
        for n in 0..5 {
            append(&store, &record(20 + n)).unwrap();
        }
        let entries = read(&store, 2).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].status, 24);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rotates_to_the_newest_entries() {
        let (store, dir) = store();
        for n in 0..(MAX_ENTRIES as u16 + 25) {
            append(&store, &record(if n > 255 { 200 } else { n })).unwrap();
        }
        assert_eq!(len(&store).unwrap(), MAX_ENTRIES);
        assert_eq!(read(&store, MAX_ENTRIES).unwrap().len(), MAX_ENTRIES);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn truncates_bodies_without_splitting_a_character() {
        let body = "é".repeat(5_000); // two bytes each, so a byte cap can land mid-character
        let cut = truncate(&body, 10);
        assert!(cut.starts_with("ééééé"), "got {cut:?}");
        assert!(!cut.contains('\u{fffd}'), "split a character: {cut:?}");
        assert!(cut.contains("4995 chars truncated"), "got {cut:?}");
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("", 10), "");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let (store, dir) = store();
        append(&store, &record(20)).unwrap();
        let mut text = fs::read_to_string(store.history_path()).unwrap();
        text.insert_str(0, "not json at all\n");
        fs::write(store.history_path(), text).unwrap();
        let entries = read(&store, 10).unwrap();
        assert_eq!(entries.len(), 1);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn clear_empties_the_log() {
        let (store, dir) = store();
        append(&store, &record(20)).unwrap();
        clear(&store).unwrap();
        assert_eq!(len(&store).unwrap(), 0);
        assert!(read(&store, 5).unwrap().is_empty());
        fs::remove_dir_all(dir).ok();
    }
}
