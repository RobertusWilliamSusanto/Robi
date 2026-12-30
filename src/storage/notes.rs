use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::atomic_write_json;

pub const NOTES_FILE_NAME: &str = "notes.json";
pub const MAX_NOTES: usize = 5;
pub const NOTE_MAX_CHARS: usize = 8_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct NoteItem {
    pub id: u32,
    pub title: String,
    pub body: String,
    pub summary: String,
    pub updated_at_unix: u64,
}

impl Default for NoteItem {
    fn default() -> Self {
        Self {
            id: 1,
            title: "Note 1".to_string(),
            body: String::new(),
            summary: String::new(),
            updated_at_unix: 0,
        }
    }
}

impl NoteItem {
    pub fn empty_slot(id: u32) -> Self {
        Self {
            id,
            title: format!("Note {id}"),
            body: String::new(),
            summary: String::new(),
            updated_at_unix: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct NotesStore {
    pub schema_version: u32,
    pub active_id: u32,
    pub notes: Vec<NoteItem>,
}

impl Default for NotesStore {
    fn default() -> Self {
        Self {
            schema_version: 1,
            active_id: 1,
            notes: (1..=MAX_NOTES as u32).map(NoteItem::empty_slot).collect(),
        }
    }
}

/// Normalizes CRLF/CR line endings to LF and truncates at `NOTE_MAX_CHARS` scalar values.
pub fn clamp_note_body(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.chars().count() <= NOTE_MAX_CHARS {
        normalized
    } else {
        normalized.chars().take(NOTE_MAX_CHARS).collect()
    }
}

pub fn derive_note_title(body: &str, id: u32) -> String {
    let first = body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if first.is_empty() {
        return format!("Note {id}");
    }
    if first.chars().count() <= 24 {
        first.to_string()
    } else {
        let mut s: String = first.chars().take(23).collect();
        s.push('…');
        s
    }
}

impl NotesStore {
    pub fn normalize(&mut self) {
        let mut slots: Vec<NoteItem> = (1..=MAX_NOTES as u32).map(NoteItem::empty_slot).collect();
        for item in self.notes.drain(..) {
            if (1..=MAX_NOTES as u32).contains(&item.id) {
                let idx = (item.id - 1) as usize;
                let body = clamp_note_body(&item.body);
                let title = if item.title.trim().is_empty() {
                    derive_note_title(&body, item.id)
                } else {
                    item.title
                };
                slots[idx] = NoteItem {
                    id: item.id,
                    title,
                    body,
                    summary: item.summary,
                    updated_at_unix: item.updated_at_unix,
                };
            }
        }
        self.schema_version = 1;
        self.notes = slots;
        if !(1..=MAX_NOTES as u32).contains(&self.active_id) {
            self.active_id = 1;
        }
    }
}

pub fn notes_path(dir: &Path) -> PathBuf {
    dir.join(NOTES_FILE_NAME)
}

/// Strictly read-only: returns defaults without creating directories or writing files.
pub fn load_or_default(dir: &Path) -> NotesStore {
    let path = notes_path(dir);
    let Ok(bytes) = fs::read(&path) else {
        return NotesStore::default();
    };
    let mut store: NotesStore = serde_json::from_slice(&bytes).unwrap_or_default();
    store.normalize();
    store
}

pub fn save(dir: &Path, store: &NotesStore) -> Result<(), String> {
    atomic_write_json(&notes_path(dir), store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_store_round_trips_atomically() {
        let tmp = std::env::temp_dir().join("robi_notes_storage_test");
        let _ = fs::remove_dir_all(&tmp);

        let mut store = NotesStore {
            active_id: 3,
            ..Default::default()
        };
        store.notes[2].body = "Line 1\nLine 2".to_string();
        store.notes[2].title = derive_note_title(&store.notes[2].body, 3);
        store.notes[2].summary = "- Key point".to_string();
        store.notes[2].updated_at_unix = 1234;

        save(&tmp, &store).unwrap();
        let loaded = load_or_default(&tmp);
        assert_eq!(loaded, store);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_normalizes_missing_extra_and_invalid_active_id() {
        let tmp = std::env::temp_dir().join("robi_notes_normalize_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let raw = r#"{
            "schema_version": 1,
            "active_id": 99,
            "notes": [
                { "id": 2, "title": "", "body": "Lecture 1\r\nAlgorithms", "summary": "", "updated_at_unix": 50 },
                { "id": 9, "title": "Ignored", "body": "Extra", "summary": "", "updated_at_unix": 60 }
            ]
        }"#;
        fs::write(notes_path(&tmp), raw).unwrap();

        let loaded = load_or_default(&tmp);
        assert_eq!(loaded.notes.len(), MAX_NOTES);
        assert_eq!(loaded.active_id, 1);
        assert_eq!(loaded.notes[0].id, 1);
        assert_eq!(loaded.notes[1].body, "Lecture 1\nAlgorithms");
        assert_eq!(loaded.notes[1].title, "Lecture 1");
        assert_eq!(loaded.notes[4].id, 5);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn clamp_note_body_enforces_8000_chars_and_lf() {
        let crlf = format!("a\r\nb\rc{}", "x".repeat(NOTE_MAX_CHARS + 50));
        let clamped = clamp_note_body(&crlf);
        assert!(!clamped.contains('\r'));
        assert!(clamped.starts_with("a\nb\nc"));
        assert_eq!(clamped.chars().count(), NOTE_MAX_CHARS);
    }

    #[test]
    fn derive_title_handles_empty_and_long_lines() {
        assert_eq!(derive_note_title("   \n  ", 4), "Note 4");
        assert_eq!(
            derive_note_title("\n  Short heading\nBody", 1),
            "Short heading"
        );
        let long = "a".repeat(40);
        let title = derive_note_title(&long, 2);
        assert_eq!(title.chars().count(), 24);
        assert!(title.ends_with('…'));
    }
}
