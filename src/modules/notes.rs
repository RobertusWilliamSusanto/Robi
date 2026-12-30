use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use crate::storage::notes::{self, clamp_note_body, derive_note_title, NoteItem, NotesStore};

use super::ai_translate::{
    build_note_summary_gemini_json, build_note_summary_ollama_json, execute_ai_json_request,
    AiProvider, AiTranslateState, StatusTone, SUBMIT_COOLDOWN_SECS,
};
use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub struct NotesState {
    pub store: NotesStore,
    pub dirty: bool,
    pub summary_expanded: bool,
    pub summary_scroll_y_dip: f32,
    pub loading: bool,
    pub status_msg: Option<String>,
    pub status_tone: StatusTone,
    pub generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl Default for NotesState {
    fn default() -> Self {
        Self {
            store: NotesStore::default(),
            dirty: false,
            summary_expanded: false,
            summary_scroll_y_dip: 0.0,
            loading: false,
            status_msg: None,
            status_tone: StatusTone::Info,
            generation: 0,
            cancel: None,
        }
    }
}

impl NotesState {
    pub fn load_from_dir(dir: &Path) -> Self {
        Self {
            store: notes::load_or_default(dir),
            ..Default::default()
        }
    }

    pub fn active_note(&self) -> &NoteItem {
        let idx = (self.store.active_id.saturating_sub(1) as usize)
            .min(self.store.notes.len().saturating_sub(1));
        &self.store.notes[idx]
    }

    pub fn active_note_mut(&mut self) -> &mut NoteItem {
        let idx = (self.store.active_id.saturating_sub(1) as usize)
            .min(self.store.notes.len().saturating_sub(1));
        &mut self.store.notes[idx]
    }

    pub fn show_summary_pane(&self) -> bool {
        self.summary_expanded && !self.active_note().summary.is_empty()
    }

    pub fn set_status(&mut self, tone: StatusTone, msg: impl Into<String>) {
        self.status_tone = tone;
        self.status_msg = Some(msg.into());
    }

    pub fn clear_status(&mut self) {
        self.status_msg = None;
        self.status_tone = StatusTone::Info;
    }

    pub fn select_note(&mut self, id: u32, storage_dir: &Path) -> bool {
        if !(1..=notes::MAX_NOTES as u32).contains(&id) || id == self.store.active_id {
            return false;
        }
        let _ = self.flush_if_dirty(storage_dir);
        self.store.active_id = id;
        self.summary_expanded = false;
        self.summary_scroll_y_dip = 0.0;
        self.clear_status();
        true
    }

    pub fn on_body_edited(&mut self, raw: &str, now_unix: u64) -> bool {
        let clamped = clamp_note_body(raw);
        let note = self.active_note_mut();
        if note.body == clamped {
            return false;
        }
        let id = note.id;
        note.title = derive_note_title(&clamped, id);
        note.body = clamped;
        note.updated_at_unix = now_unix;
        self.dirty = true;
        true
    }

    pub fn flush_if_dirty(&mut self, storage_dir: &Path) -> bool {
        if !self.dirty {
            return false;
        }
        self.dirty = false;
        if let Err(err) = notes::save(storage_dir, &self.store) {
            self.dirty = true;
            self.set_status(StatusTone::Error, err);
            return false;
        }
        true
    }

    pub fn toggle_summary(&mut self) {
        if !self.active_note().summary.is_empty() {
            self.summary_expanded = !self.summary_expanded;
            self.summary_scroll_y_dip = 0.0;
        }
    }

    pub fn summarize(
        &mut self,
        ai: &mut AiTranslateState,
        now: Instant,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
    ) {
        if ai.needs_onboarding() {
            self.set_status(
                StatusTone::Warning,
                "Save a Gemini key or switch to Ollama in Ask tab.",
            );
            return;
        }
        let body_text = self.active_note().body.trim().to_string();
        if body_text.is_empty() {
            self.set_status(StatusTone::Warning, "Write a note first.");
            return;
        }
        if let Some(last) = ai.last_submit {
            if now.duration_since(last).as_secs() < SUBMIT_COOLDOWN_SECS {
                self.set_status(StatusTone::Warning, "Wait 3s between requests.");
                return;
            }
        }

        self.cancel_inflight();
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let note_id = self.store.active_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.cancel = Some(cancel);

        ai.last_submit = Some(now);
        self.loading = true;
        self.clear_status();

        let provider = ai.provider;
        let gemini_model = ai.gemini_model.clone();
        let enc_key = ai.encrypted_gemini_key_b64.clone();
        let ollama_endpoint = ai.ollama_endpoint.clone();
        let ollama_model = ai.ollama_model.clone();

        thread::spawn(move || {
            let payload = match provider {
                AiProvider::Gemini => build_note_summary_gemini_json(&body_text),
                AiProvider::Ollama => build_note_summary_ollama_json(&ollama_model, &body_text),
            };
            let (result, status_tone) = execute_ai_json_request(
                provider,
                &gemini_model,
                &enc_key,
                &ollama_endpoint,
                &payload,
                &cancel_worker,
            );
            if !cancel_worker.load(Ordering::Acquire) {
                queue.push(WorkerEvent::NoteSummary {
                    generation,
                    note_id,
                    result,
                    status_tone,
                });
                notifier.notify_worker_event();
            }
        });
    }

    pub fn cancel_inflight(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.loading = false;
    }

    pub fn apply_event(&mut self, event: WorkerEvent, storage_dir: &Path, now_unix: u64) -> bool {
        let WorkerEvent::NoteSummary {
            generation,
            note_id,
            result,
            status_tone,
        } = event
        else {
            return false;
        };
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok(summary) => {
                if let Some(note) = self.store.notes.iter_mut().find(|n| n.id == note_id) {
                    note.summary = summary;
                    note.updated_at_unix = now_unix;
                }
                self.dirty = false;
                if let Err(err) = notes::save(storage_dir, &self.store) {
                    self.set_status(StatusTone::Error, err);
                } else {
                    self.clear_status();
                }
                if self.store.active_id == note_id {
                    self.summary_expanded = true;
                    self.summary_scroll_y_dip = 0.0;
                }
            }
            Err(msg) => {
                self.set_status(status_tone, msg);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn edit_dirty_flush_and_switch_persist_notes() {
        let tmp = std::env::temp_dir().join("robi_notes_state_test");
        let _ = std::fs::remove_dir_all(&tmp);

        let mut st = NotesState::default();
        assert!(!st.flush_if_dirty(&tmp));
        assert!(!notes::notes_path(&tmp).exists());

        assert!(st.on_body_edited("Operating Systems", 100));
        assert!(!st.on_body_edited("Operating Systems", 101));
        assert!(st.dirty);

        assert!(st.select_note(2, &tmp));
        assert!(!st.dirty);
        assert_eq!(st.store.active_id, 2);

        let reloaded = notes::load_or_default(&tmp);
        assert_eq!(reloaded.notes[0].body, "Operating Systems");
        assert_eq!(reloaded.notes[0].title, "Operating Systems");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn summarize_enforces_shared_cooldown_and_applies_result() {
        let tmp = std::env::temp_dir().join("robi_notes_summary_test");
        let _ = std::fs::remove_dir_all(&tmp);

        let mut st = NotesState::default();
        let mut ai = AiTranslateState::from_config(&crate::storage::config::AiConfig {
            provider: "ollama".to_string(),
            ..Default::default()
        });
        st.on_body_edited("Binary trees balance search time.", 10);

        let t0 = Instant::now();
        ai.last_submit = Some(t0);
        st.summarize(
            &mut ai,
            t0 + Duration::from_secs(1),
            UiNotifier(0),
            WorkerEventQueue::default(),
        );
        assert!(!st.loading);
        assert_eq!(st.status_tone, StatusTone::Warning);

        st.generation = 4;
        assert!(st.apply_event(
            WorkerEvent::NoteSummary {
                generation: 4,
                note_id: 1,
                result: Ok("- Balances lookup depth\n- O(log n) typical".to_string()),
                status_tone: StatusTone::Success,
            },
            &tmp,
            20,
        ));
        assert!(st.show_summary_pane());
        assert_eq!(
            notes::load_or_default(&tmp).notes[0].summary,
            "- Balances lookup depth\n- O(log n) typical"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
