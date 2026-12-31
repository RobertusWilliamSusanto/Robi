use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::storage::atomic_write_json;
use crate::win32::http_winhttp::{http_request, HttpTimeouts};
use crate::win32::media_smtc::{
    anchor_position_ms, spawn_smtc_worker, MediaPlaybackStatus, MediaSnapshot, SmtcWorkerHandle,
};

use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub const LRCLIB_API_GET: &str = "https://lrclib.net/api/get";
pub const LRCLIB_API_SEARCH: &str = "https://lrclib.net/api/search";
pub const LYRICS_CACHE_FILE: &str = "lyrics_cache.json";
pub const MAX_CACHED_TRACKS: usize = 50;
const MAX_DURATION_DIFF_MS: u64 = 20_000;

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Strips YouTube Music's `" - Topic"` artist suffix (case-insensitive).
pub fn sanitize_artist(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    loop {
        let lower = s.to_ascii_lowercase();
        if lower.ends_with(" - topic") {
            let keep = s.len().saturating_sub(" - topic".len());
            s.truncate(keep);
            s = s.trim_end().to_string();
        } else {
            break;
        }
    }
    collapse_spaces(&s)
}

/// Strips common YouTube Music / video tags from track titles (case-insensitive).
pub fn sanitize_title(raw: &str) -> String {
    const TAGS: &[&str] = &[
        "(official music video)",
        "[official music video]",
        "(official lyric video)",
        "[official lyric video]",
        "(official video)",
        "[official video]",
        "(official audio)",
        "[official audio]",
        "(lyric video)",
        "[lyric video]",
        "(lyrics)",
        "[lyrics]",
        "(audio)",
        "[audio]",
    ];

    let mut s = raw.trim().to_string();
    loop {
        let lower = s.to_ascii_lowercase();
        let mut removed = false;
        for tag in TAGS {
            if let Some(pos) = lower.find(tag) {
                s.replace_range(pos..pos + tag.len(), " ");
                removed = true;
                break;
            }
        }
        if !removed {
            break;
        }
    }
    let collapsed = collapse_spaces(&s);
    collapsed
        .trim_end_matches(|c: char| c == '-' || c == '|' || c.is_whitespace())
        .to_string()
}

/// Returns the first artist before common collaboration separators (case-insensitive).
pub fn extract_primary_artist(artist: &str) -> &str {
    const SEPS: &[&str] = &[",", "&", " feat. ", " ft. ", " featuring ", " with ", " x "];
    let trimmed = artist.trim();
    if trimmed.is_empty() {
        return "";
    }
    // ASCII case-folding preserves UTF-8 byte offsets 1:1.
    let lower = trimmed.to_ascii_lowercase();
    if let Some(idx) = SEPS.iter().filter_map(|sep| lower.find(sep)).min() {
        let primary = trimmed[..idx].trim();
        if !primary.is_empty() {
            return primary;
        }
    }
    trimmed
}

/// Strips parenthetical and bracketed version suffixes (`(...)`, `[...]`) while keeping a non-empty core title.
pub fn strip_version_tags(title: &str) -> String {
    let original = collapse_spaces(title);
    if original.is_empty() || !original.contains(['(', '[']) {
        return original;
    }
    let mut out = String::with_capacity(original.len());
    let mut paren_depth: usize = 0;
    let mut bracket_depth: usize = 0;
    for ch in original.chars() {
        match ch {
            '(' => {
                if paren_depth == 0 && bracket_depth == 0 {
                    out.push(' ');
                }
                paren_depth += 1;
            }
            '[' => {
                if paren_depth == 0 && bracket_depth == 0 {
                    out.push(' ');
                }
                bracket_depth += 1;
            }
            ')' => {
                if paren_depth > 0 {
                    paren_depth -= 1;
                } else if bracket_depth == 0 {
                    out.push(ch);
                }
            }
            ']' => {
                if bracket_depth > 0 {
                    bracket_depth -= 1;
                } else if paren_depth == 0 {
                    out.push(ch);
                }
            }
            _ if paren_depth == 0 && bracket_depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let collapsed = collapse_spaces(&out);
    let cleaned = collapsed.trim_matches(|c: char| c == '-' || c == '|' || c.is_whitespace());
    if cleaned.is_empty() {
        original
    } else {
        cleaned.to_string()
    }
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

pub fn normalized_track_key(artist: &str, title: &str) -> String {
    format!(
        "{}\u{1f}{}",
        artist.to_ascii_lowercase(),
        title.to_ascii_lowercase()
    )
}

/// RFC-3986 percent-encoding for URL query values (zero extra crates).
pub fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

pub fn build_lrclib_url(artist: &str, title: &str, duration_secs: u64) -> String {
    let mut url = format!(
        "{LRCLIB_API_GET}?artist_name={}&track_name={}",
        url_encode_query(artist),
        url_encode_query(title),
    );
    if duration_secs > 0 {
        url.push_str("&duration=");
        url.push_str(&duration_secs.to_string());
    }
    url
}

pub fn build_lrclib_search_structured_url(artist: &str, title: &str) -> String {
    format!(
        "{LRCLIB_API_SEARCH}?artist_name={}&track_name={}",
        url_encode_query(artist),
        url_encode_query(title),
    )
}

pub fn build_lrclib_search_query_url(artist: &str, title: &str) -> String {
    let q = format!("{artist} {title}");
    format!("{LRCLIB_API_SEARCH}?q={}", url_encode_query(q.trim()))
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (mm_s, rest) = tag.split_once(':')?;
    if mm_s.is_empty() || !mm_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let minutes = mm_s.parse::<u64>().ok()?;
    let (ss_s, frac_s) = match rest.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    if ss_s.is_empty() || !ss_s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds = ss_s.parse::<u64>().ok()?;
    if seconds >= 60 {
        return None;
    }
    let ms = match frac_s {
        None => 0,
        Some(f) if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) => return None,
        Some(f) if f.len() == 1 => f.parse::<u64>().ok()? * 100,
        Some(f) if f.len() == 2 => f.parse::<u64>().ok()? * 10,
        Some(f) => f[..3].parse::<u64>().ok()?,
    };
    Some((minutes * 60 + seconds) * 1_000 + ms)
}

/// Parses LRC text into a timestamp-sorted `Vec<(timestamp_ms, lyric_line)>`.
/// Supports multiple timestamps per line and skips metadata or malformed lines.
pub fn parse_lrc(raw: &str) -> Vec<(u64, String)> {
    let mut entries = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut timestamps = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some(close_idx) = after_open.find(']') else {
                timestamps.clear();
                break;
            };
            let tag = &after_open[..close_idx];
            match parse_lrc_timestamp(tag) {
                Some(ms) => {
                    timestamps.push(ms);
                    rest = after_open[close_idx + 1..].trim_start();
                }
                None => {
                    // Metadata tag (e.g. [ar:...]) or malformed bracket before lyric text.
                    timestamps.clear();
                    break;
                }
            }
        }
        if timestamps.is_empty() {
            continue;
        }
        let text = rest.trim().to_string();
        for ms in timestamps {
            entries.push((ms, text.clone()));
        }
    }
    entries.sort_by_key(|(ts, _)| *ts);
    entries
}

/// Returns the active lyric index whose timestamp is `<= pos_ms`.
pub fn active_line_index(lines: &[(u64, String)], pos_ms: u64) -> Option<usize> {
    lines
        .partition_point(|(ts, _)| *ts <= pos_ms)
        .checked_sub(1)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LyricsContent {
    Synced(Vec<(u64, String)>),
    Plain(String),
    NotFound,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LyricsCacheEntry {
    pub key: String,
    pub content: LyricsContent,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LyricsCache {
    pub schema_version: u32,
    pub entries: Vec<LyricsCacheEntry>,
}

impl Default for LyricsCache {
    fn default() -> Self {
        Self {
            schema_version: 1,
            entries: Vec::new(),
        }
    }
}

impl LyricsCache {
    pub fn get(&self, key: &str) -> Option<&LyricsContent> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.key == key)
            .map(|e| &e.content)
    }

    pub fn insert(&mut self, key: String, content: LyricsContent) {
        self.entries.retain(|e| e.key != key);
        self.entries.push(LyricsCacheEntry { key, content });
        if self.entries.len() > MAX_CACHED_TRACKS {
            let drop_n = self.entries.len() - MAX_CACHED_TRACKS;
            self.entries.drain(0..drop_n);
        }
    }
}

pub fn lyrics_cache_path(dir: &Path) -> PathBuf {
    dir.join(LYRICS_CACHE_FILE)
}

pub fn load_cache_or_default(dir: &Path) -> LyricsCache {
    let Ok(bytes) = fs::read(lyrics_cache_path(dir)) else {
        return LyricsCache::default();
    };
    let mut cache: LyricsCache = serde_json::from_slice(&bytes).unwrap_or_default();
    // Never retain stale NotFound entries on disk so future retries can discover newly uploaded lyrics.
    cache
        .entries
        .retain(|e| !matches!(e.content, LyricsContent::NotFound));
    cache
}

pub fn save_cache(dir: &Path, cache: &LyricsCache) -> Result<(), String> {
    atomic_write_json(&lyrics_cache_path(dir), cache)
}

#[derive(Deserialize)]
struct LrclibResponse {
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    instrumental: Option<bool>,
}

#[derive(Deserialize)]
struct LrclibSearchItem {
    #[serde(rename = "trackName")]
    track_name: Option<String>,
    #[serde(rename = "artistName")]
    artist_name: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain_lyrics: Option<String>,
    instrumental: Option<bool>,
    duration: Option<f64>,
}

fn normalize_match_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn normalized_title_pair_matches(target: &str, cand: &str) -> bool {
    if target.is_empty() || cand.is_empty() {
        return false;
    }
    if cand == target {
        return true;
    }
    if cand.chars().count() >= 3
        && target.chars().count() >= 3
        && (cand.contains(target) || target.contains(cand))
    {
        return true;
    }
    let primary: Vec<&str> = target
        .split_whitespace()
        .filter(|t| t.chars().count() >= 3)
        .collect();
    let tokens: Vec<&str> = if primary.is_empty() {
        target.split_whitespace().collect()
    } else {
        primary
    };
    !tokens.is_empty() && tokens.iter().all(|tok| cand.contains(tok))
}

fn title_matches(target_title: &str, cand_title: &str) -> bool {
    let target_clean = sanitize_title(target_title);
    let cand_clean = sanitize_title(cand_title);
    if normalized_title_pair_matches(
        &normalize_match_text(&target_clean),
        &normalize_match_text(&cand_clean),
    ) {
        return true;
    }
    normalized_title_pair_matches(
        &normalize_match_text(&strip_version_tags(&target_clean)),
        &normalize_match_text(&strip_version_tags(&cand_clean)),
    )
}

fn artist_matches(target_artist: &str, cand_artist: &str) -> bool {
    let target_clean = sanitize_artist(target_artist);
    let target = normalize_match_text(&target_clean);
    if target.is_empty() {
        return true;
    }
    let cand_clean = sanitize_artist(cand_artist);
    let cand = normalize_match_text(&cand_clean);
    if cand.is_empty() {
        return false;
    }
    if cand == target || cand.contains(&target) || target.contains(&cand) {
        return true;
    }
    let target_p = normalize_match_text(extract_primary_artist(&target_clean));
    let cand_p = normalize_match_text(extract_primary_artist(&cand_clean));
    !target_p.is_empty()
        && !cand_p.is_empty()
        && (cand_p == target_p || cand_p.contains(&target_p) || target_p.contains(&cand_p))
}

fn extract_lyrics_content(
    synced_lyrics: Option<&str>,
    plain_lyrics: Option<&str>,
    instrumental: Option<bool>,
) -> Option<LyricsContent> {
    if let Some(synced) = synced_lyrics {
        let lines = parse_lrc(synced);
        if !lines.is_empty() {
            return Some(LyricsContent::Synced(lines));
        }
    }
    if instrumental == Some(true) {
        return Some(LyricsContent::Plain("♪ Instrumental".to_string()));
    }
    if let Some(plain) = plain_lyrics {
        if let Some(first_line) = plain.lines().map(str::trim).find(|l| !l.is_empty()) {
            return Some(LyricsContent::Plain(first_line.to_string()));
        }
    }
    None
}

fn extract_plain_fallback_content(
    synced_lyrics: Option<&str>,
    plain_lyrics: Option<&str>,
    instrumental: Option<bool>,
) -> Option<LyricsContent> {
    if instrumental == Some(true) {
        return Some(LyricsContent::Plain("♪ Instrumental".to_string()));
    }
    if let Some(plain) = plain_lyrics {
        if let Some(first_line) = plain.lines().map(str::trim).find(|l| !l.is_empty()) {
            return Some(LyricsContent::Plain(first_line.to_string()));
        }
    }
    if let Some(synced) = synced_lyrics {
        if let Some((_, first_line)) = parse_lrc(synced)
            .into_iter()
            .find(|(_, line)| !line.trim().is_empty())
        {
            return Some(LyricsContent::Plain(first_line));
        }
    }
    None
}

pub fn parse_lrclib_response(bytes: &[u8]) -> Result<LyricsContent, String> {
    let resp: LrclibResponse =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid LRCLIB JSON: {e}"))?;
    Ok(extract_lyrics_content(
        resp.synced_lyrics.as_deref(),
        resp.plain_lyrics.as_deref(),
        resp.instrumental,
    )
    .unwrap_or(LyricsContent::NotFound))
}

/// Splits a packed YouTube title like `"Artist - Title"` or `"Title - Artist"` once.
/// Requires spaces around `-`, `–`, or `—` so hyphenated words stay intact.
pub fn split_artist_title(title: &str) -> Option<(&str, &str)> {
    for sep in [" - ", " – ", " — "] {
        if let Some((left, right)) = title.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if !l.is_empty() && !r.is_empty() {
                return Some((l, r));
            }
        }
    }
    None
}

/// Selects the best matching LRCLIB search candidate while blocking wrong-song matches.
pub fn select_best_search_candidate(
    bytes: &[u8],
    target_title: &str,
    target_artist: &str,
    target_duration_ms: u64,
) -> Result<LyricsContent, String> {
    select_best_search_candidate_pairs(bytes, &[(target_title, target_artist)], target_duration_ms)
}

/// Scores LRCLIB search candidates against one or more `(target_title, target_artist)` pairs.
pub fn select_best_search_candidate_pairs(
    bytes: &[u8],
    targets: &[(&str, &str)],
    target_duration_ms: u64,
) -> Result<LyricsContent, String> {
    let items: Vec<LrclibSearchItem> =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid LRCLIB search JSON: {e}"))?;

    let mut best: Option<((u8, u8, u8, u64), LyricsContent)> = None;
    for item in items {
        let Some(ref cand_title) = item.track_name else {
            continue;
        };
        let dur_diff = item
            .duration
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|secs| ((secs * 1_000.0).round() as u64).abs_diff(target_duration_ms));
        let duration_too_far =
            target_duration_ms > 0 && dur_diff.is_some_and(|d| d > MAX_DURATION_DIFF_MS);
        // Degrade >20s matches to plain text so out-of-sync timestamps never drift on remixes.
        let content_opt = if duration_too_far {
            extract_plain_fallback_content(
                item.synced_lyrics.as_deref(),
                item.plain_lyrics.as_deref(),
                item.instrumental,
            )
        } else {
            extract_lyrics_content(
                item.synced_lyrics.as_deref(),
                item.plain_lyrics.as_deref(),
                item.instrumental,
            )
        };
        let Some(content) = content_opt else {
            continue;
        };
        let extreme_dur_penalty =
            if target_duration_ms == 0 || dur_diff.is_some_and(|d| d <= MAX_DURATION_DIFF_MS) {
                0u8
            } else {
                1u8
            };
        let is_not_synced = u8::from(!matches!(content, LyricsContent::Synced(_)));
        let dur_dist = dur_diff.unwrap_or(u64::MAX);

        let mut item_best_rank: Option<(u8, u8, u8, u64)> = None;
        for &(target_title, target_artist) in targets {
            if !title_matches(target_title, cand_title) {
                continue;
            }
            let artist_mismatch = u8::from(
                !item
                    .artist_name
                    .as_deref()
                    .is_some_and(|a| artist_matches(target_artist, a))
                    && !target_artist.trim().is_empty(),
            );
            if duration_too_far && artist_mismatch == 1 {
                continue;
            }
            let rank = (
                extreme_dur_penalty,
                is_not_synced,
                artist_mismatch,
                dur_dist,
            );
            if item_best_rank.is_none_or(|b| rank < b) {
                item_best_rank = Some(rank);
            }
        }

        if let Some(rank) = item_best_rank {
            if best.as_ref().is_none_or(|(b_rank, _)| rank < *b_rank) {
                best = Some((rank, content));
            }
        }
    }

    Ok(best
        .map(|(_, content)| content)
        .unwrap_or(LyricsContent::NotFound))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaUpdateEffect {
    pub needs_debounce: bool,
    pub needs_repaint: bool,
}

pub struct LyricsState {
    smtc_handle: Option<SmtcWorkerHandle>,
    smtc_generation: u64,
    fetch_generation: u64,
    fetch_cancel: Option<Arc<AtomicBool>>,
    cache: Option<LyricsCache>,
    session_misses: HashSet<String>,
    pub status: MediaPlaybackStatus,
    pub artist: String,
    pub title: String,
    pub duration_ms: u64,
    pub base_position_ms: u64,
    captured_at: Instant,
    current_track_key: String,
    pending_fetch: Option<(String, String, String, u64)>,
    pub content: Option<LyricsContent>,
    pub loading: bool,
    pub active_line_idx: Option<usize>,
}

impl Default for LyricsState {
    fn default() -> Self {
        Self {
            smtc_handle: None,
            smtc_generation: 0,
            fetch_generation: 0,
            fetch_cancel: None,
            cache: None,
            session_misses: HashSet::new(),
            status: MediaPlaybackStatus::Stopped,
            artist: String::new(),
            title: String::new(),
            duration_ms: 0,
            base_position_ms: 0,
            captured_at: Instant::now(),
            current_track_key: String::new(),
            pending_fetch: None,
            content: None,
            loading: false,
            active_line_idx: None,
        }
    }
}

impl LyricsState {
    pub fn start_smtc(&mut self, notifier: UiNotifier, queue: WorkerEventQueue) {
        if self.smtc_handle.is_some() {
            return;
        }
        self.smtc_generation = self.smtc_generation.wrapping_add(1);
        self.smtc_handle = Some(spawn_smtc_worker(self.smtc_generation, notifier, queue));
    }

    pub fn stop_smtc(&mut self) {
        self.smtc_generation = self.smtc_generation.wrapping_add(1);
        self.smtc_handle = None;
        self.cancel_fetch();
        self.status = MediaPlaybackStatus::Stopped;
        self.artist.clear();
        self.title.clear();
        self.duration_ms = 0;
        self.base_position_ms = 0;
        self.current_track_key.clear();
        self.pending_fetch = None;
        self.content = None;
        self.active_line_idx = None;
    }

    pub fn is_playing(&self) -> bool {
        self.status == MediaPlaybackStatus::Playing
            && (!self.title.is_empty() || !self.artist.is_empty())
    }

    pub fn has_synced_lines(&self) -> bool {
        matches!(self.content, Some(LyricsContent::Synced(ref lines)) if !lines.is_empty())
    }

    pub fn current_position_ms(&self, now: Instant) -> u64 {
        let pos = if self.status == MediaPlaybackStatus::Playing {
            let elapsed = now.duration_since(self.captured_at).as_millis() as u64;
            self.base_position_ms.saturating_add(elapsed)
        } else {
            self.base_position_ms
        };
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }

    /// Advances active line index; returns `true` only when the index actually changed.
    pub fn advance_tick(&mut self, now: Instant) -> bool {
        let Some(LyricsContent::Synced(ref lines)) = self.content else {
            return false;
        };
        let next = active_line_index(lines, self.current_position_ms(now));
        if next != self.active_line_idx {
            self.active_line_idx = next;
            true
        } else {
            false
        }
    }

    pub fn display_line(&self) -> (String, bool) {
        let track_label = match (self.title.is_empty(), self.artist.is_empty()) {
            (false, false) => format!("{} — {}", self.title, self.artist),
            (false, true) => self.title.clone(),
            (true, false) => self.artist.clone(),
            (true, true) => "Playing".to_string(),
        };
        match &self.content {
            Some(LyricsContent::Synced(lines)) => {
                if let Some(idx) = self.active_line_idx {
                    if let Some((_, line)) = lines.get(idx) {
                        if !line.is_empty() {
                            return (line.clone(), true);
                        }
                    }
                }
                (format!("♪ {track_label}"), false)
            }
            Some(LyricsContent::Plain(line)) if !line.is_empty() => (line.clone(), false),
            Some(LyricsContent::NotFound) => {
                if self.title.is_empty() {
                    ("No lyrics found".to_string(), false)
                } else {
                    (format!("No lyrics found · {}", self.title), false)
                }
            }
            _ => (format!("♪ {track_label}"), false),
        }
    }

    pub fn apply_media_update(
        &mut self,
        generation: u64,
        snapshot: Option<MediaSnapshot>,
        now: Instant,
        now_unix_ms: u64,
    ) -> MediaUpdateEffect {
        if generation != self.smtc_generation {
            return MediaUpdateEffect {
                needs_debounce: false,
                needs_repaint: false,
            };
        }
        let Some(s) = snapshot else {
            let changed = self.status != MediaPlaybackStatus::Stopped
                || !self.title.is_empty()
                || !self.artist.is_empty();
            self.cancel_fetch();
            self.status = MediaPlaybackStatus::Stopped;
            self.artist.clear();
            self.title.clear();
            self.duration_ms = 0;
            self.base_position_ms = 0;
            self.current_track_key.clear();
            self.pending_fetch = None;
            self.content = None;
            self.active_line_idx = None;
            return MediaUpdateEffect {
                needs_debounce: false,
                needs_repaint: changed,
            };
        };

        let artist = sanitize_artist(&s.artist);
        let title = sanitize_title(&s.title);
        let prev_status = self.status;
        self.status = s.status;
        self.duration_ms = s.duration_ms;
        self.base_position_ms = anchor_position_ms(
            s.position_ms,
            s.last_updated_unix_ms,
            now_unix_ms,
            s.duration_ms,
            s.status == MediaPlaybackStatus::Playing,
        );
        self.captured_at = now;

        // Skip empty artist+title tracks (or empty title) — never send empty LRCLIB queries.
        if artist.is_empty() && title.is_empty() {
            self.artist.clear();
            self.title.clear();
            self.current_track_key.clear();
            self.pending_fetch = None;
            self.content = None;
            self.active_line_idx = None;
            return MediaUpdateEffect {
                needs_debounce: false,
                needs_repaint: prev_status != self.status,
            };
        }

        let key = normalized_track_key(&artist, &title);
        let track_changed = key != self.current_track_key;
        self.artist = artist.clone();
        self.title = title.clone();

        if track_changed {
            self.cancel_fetch();
            self.current_track_key = key.clone();
            self.content = None;
            self.active_line_idx = None;
            if title.is_empty() {
                self.pending_fetch = None;
                return MediaUpdateEffect {
                    needs_debounce: false,
                    needs_repaint: true,
                };
            }
            self.pending_fetch = Some((key, artist, title, s.duration_ms / 1_000));
            return MediaUpdateEffect {
                needs_debounce: true,
                needs_repaint: true,
            };
        }

        let line_changed = self.advance_tick(now);
        MediaUpdateEffect {
            needs_debounce: false,
            needs_repaint: line_changed || prev_status != self.status,
        }
    }

    pub fn trigger_pending_fetch(
        &mut self,
        storage_dir: &Path,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
    ) -> bool {
        let Some((key, artist, title, duration_secs)) = self.pending_fetch.take() else {
            return false;
        };
        if self.session_misses.contains(&key) {
            self.content = Some(LyricsContent::NotFound);
            self.active_line_idx = None;
            return true;
        }
        if self.cache.is_none() {
            self.cache = Some(load_cache_or_default(storage_dir));
        }
        if let Some(cached) = self
            .cache
            .as_ref()
            .and_then(|c| c.get(&key))
            .filter(|c| !matches!(c, LyricsContent::NotFound))
            .cloned()
        {
            self.content = Some(cached);
            let _ = self.advance_tick(Instant::now());
            return true;
        }

        self.cancel_fetch();
        self.fetch_generation = self.fetch_generation.wrapping_add(1);
        let generation = self.fetch_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.fetch_cancel = Some(cancel);
        self.loading = true;

        let target_duration_ms = self.duration_ms;
        let get_url = build_lrclib_url(&artist, &title, duration_secs);
        thread::spawn(move || {
            let headers = [("Accept", "application/json")];
            let result = match http_request(
                "GET",
                &get_url,
                &headers,
                None,
                HttpTimeouts::LYRICS,
                &cancel_worker,
            ) {
                Ok(resp) if resp.status == 200 => parse_lrclib_response(&resp.body),
                Ok(resp) if resp.status == 404 => {
                    let split =
                        split_artist_title(&title).map(|(l, r)| (l.to_string(), r.to_string()));
                    let mut found = LyricsContent::NotFound;

                    if let Some((ref left, ref right)) = split {
                        // Branch A1: split as (artist=left, title=right) via /api/get.
                        if cancel_worker.load(Ordering::Relaxed) {
                            return;
                        }
                        let g_split = build_lrclib_url(left, right, duration_secs);
                        if let Ok(sr) = http_request(
                            "GET",
                            &g_split,
                            &headers,
                            None,
                            HttpTimeouts::LYRICS,
                            &cancel_worker,
                        ) {
                            if sr.status == 200 {
                                if let Ok(c) = parse_lrclib_response(&sr.body) {
                                    found = c;
                                }
                            }
                        }

                        // Branch A2: split as (artist=left, title=right) via /api/search.
                        if matches!(found, LyricsContent::NotFound) {
                            if cancel_worker.load(Ordering::Relaxed) {
                                return;
                            }
                            let s1 = build_lrclib_search_structured_url(left, right);
                            if let Ok(sr) = http_request(
                                "GET",
                                &s1,
                                &headers,
                                None,
                                HttpTimeouts::LYRICS,
                                &cancel_worker,
                            ) {
                                if sr.status == 200 {
                                    if let Ok(c) = select_best_search_candidate(
                                        &sr.body,
                                        right,
                                        left,
                                        target_duration_ms,
                                    ) {
                                        found = c;
                                    }
                                }
                            }
                        }

                        // Branch A3: swapped (artist=right, title=left) for "Title - Artist" uploads.
                        if matches!(found, LyricsContent::NotFound) {
                            if cancel_worker.load(Ordering::Relaxed) {
                                return;
                            }
                            let s_swap = build_lrclib_search_structured_url(right, left);
                            if let Ok(sr) = http_request(
                                "GET",
                                &s_swap,
                                &headers,
                                None,
                                HttpTimeouts::LYRICS,
                                &cancel_worker,
                            ) {
                                if sr.status == 200 {
                                    if let Ok(c) = select_best_search_candidate(
                                        &sr.body,
                                        left,
                                        right,
                                        target_duration_ms,
                                    ) {
                                        found = c;
                                    }
                                }
                            }
                        }
                    } else if !artist.is_empty() {
                        // Branch B: standard structured search when title has no separator.
                        if cancel_worker.load(Ordering::Relaxed) {
                            return;
                        }
                        let s1_url = build_lrclib_search_structured_url(&artist, &title);
                        if let Ok(sr) = http_request(
                            "GET",
                            &s1_url,
                            &headers,
                            None,
                            HttpTimeouts::LYRICS,
                            &cancel_worker,
                        ) {
                            if sr.status == 200 {
                                if let Ok(c) = select_best_search_candidate(
                                    &sr.body,
                                    &title,
                                    &artist,
                                    target_duration_ms,
                                ) {
                                    found = c;
                                }
                            }
                        }
                    }

                    let primary_artist = extract_primary_artist(&artist);
                    let base_title = strip_version_tags(&title);
                    let normalized_changed = primary_artist != artist || base_title != title;
                    let mut last_err: Option<String> = None;

                    // Existing free-text fallback for fan-upload split titles (omit noisy channel artist).
                    if matches!(found, LyricsContent::NotFound) {
                        if let Some((ref left, ref right)) = split {
                            if cancel_worker.load(Ordering::Relaxed) {
                                return;
                            }
                            let s2_url = build_lrclib_search_query_url("", &title);
                            match http_request(
                                "GET",
                                &s2_url,
                                &headers,
                                None,
                                HttpTimeouts::LYRICS,
                                &cancel_worker,
                            ) {
                                Ok(sr) if sr.status == 200 => {
                                    if let Ok(c) = select_best_search_candidate_pairs(
                                        &sr.body,
                                        &[
                                            (right.as_str(), left.as_str()),
                                            (left.as_str(), right.as_str()),
                                            (title.as_str(), ""),
                                        ],
                                        target_duration_ms,
                                    ) {
                                        found = c;
                                    }
                                }
                                Ok(sr) if sr.status == 404 => {}
                                Ok(sr) => last_err = Some(format!("LRCLIB HTTP {}", sr.status)),
                                Err(e) => last_err = Some(e),
                            }
                        }
                    }

                    // Structured search with normalized primary artist + base title (collaborations/remixes).
                    if matches!(found, LyricsContent::NotFound)
                        && normalized_changed
                        && !primary_artist.is_empty()
                    {
                        if cancel_worker.load(Ordering::Relaxed) {
                            return;
                        }
                        let norm_s_url =
                            build_lrclib_search_structured_url(primary_artist, &base_title);
                        match http_request(
                            "GET",
                            &norm_s_url,
                            &headers,
                            None,
                            HttpTimeouts::LYRICS,
                            &cancel_worker,
                        ) {
                            Ok(sr) if sr.status == 200 => {
                                if let Ok(c) = select_best_search_candidate(
                                    &sr.body,
                                    &base_title,
                                    primary_artist,
                                    target_duration_ms,
                                ) {
                                    found = c;
                                }
                            }
                            Ok(sr) if sr.status == 404 => {}
                            Ok(sr) => last_err = Some(format!("LRCLIB HTTP {}", sr.status)),
                            Err(e) => last_err = Some(e),
                        }
                    }

                    // Final free-text ?q= search using normalized primary artist + base title.
                    if matches!(found, LyricsContent::NotFound)
                        && (split.is_none() || normalized_changed)
                    {
                        if cancel_worker.load(Ordering::Relaxed) {
                            return;
                        }
                        let norm_q_url = build_lrclib_search_query_url(primary_artist, &base_title);
                        match http_request(
                            "GET",
                            &norm_q_url,
                            &headers,
                            None,
                            HttpTimeouts::LYRICS,
                            &cancel_worker,
                        ) {
                            Ok(sr) if sr.status == 200 => select_best_search_candidate(
                                &sr.body,
                                &base_title,
                                primary_artist,
                                target_duration_ms,
                            ),
                            Ok(sr) if sr.status == 404 => Ok(LyricsContent::NotFound),
                            Ok(sr) => Err(format!("LRCLIB HTTP {}", sr.status)),
                            Err(e) => Err(e),
                        }
                    } else if !matches!(found, LyricsContent::NotFound) {
                        Ok(found)
                    } else if let Some(e) = last_err {
                        Err(e)
                    } else {
                        Ok(LyricsContent::NotFound)
                    }
                }
                Ok(resp) => Err(format!("LRCLIB HTTP {}", resp.status)),
                Err(e) => Err(e),
            };
            if !cancel_worker.load(Ordering::Acquire) {
                queue.push(WorkerEvent::LyricsFetched {
                    generation,
                    track_key: key,
                    result,
                });
                notifier.notify_worker_event();
            }
        });
        false
    }

    pub fn apply_lyrics_fetched(
        &mut self,
        generation: u64,
        track_key: String,
        result: Result<LyricsContent, String>,
        storage_dir: &Path,
        now: Instant,
    ) -> bool {
        if generation != self.fetch_generation || track_key != self.current_track_key {
            return false;
        }
        self.loading = false;
        if let Ok(content) = result {
            if matches!(content, LyricsContent::NotFound) {
                // Keep misses in-memory for the current session only (never persist to disk).
                self.session_misses.insert(track_key);
            } else {
                self.session_misses.remove(&track_key);
                let cache = self
                    .cache
                    .get_or_insert_with(|| load_cache_or_default(storage_dir));
                cache.insert(track_key, content.clone());
                let _ = save_cache(storage_dir, cache);
            }
            self.content = Some(content);
            self.active_line_idx = None;
            let _ = self.advance_tick(now);
        }
        true
    }

    fn cancel_fetch(&mut self) {
        self.fetch_generation = self.fetch_generation.wrapping_add(1);
        if let Some(flag) = self.fetch_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.loading = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_multi_timestamps_precisions_and_ignores_malformed() {
        let raw = "\
[ar:Someone]
[ti:Test Song]
[01:02.5]Second line
[00:12.34][02:00.000]Chorus line
[00:99.00]Invalid seconds
[00:10]No fraction
[broken line without close
[00:15.ab]Bad fraction
plain text without brackets";
        let parsed = parse_lrc(raw);
        assert_eq!(
            parsed,
            vec![
                (10_000, "No fraction".to_string()),
                (12_340, "Chorus line".to_string()),
                (62_500, "Second line".to_string()),
                (120_000, "Chorus line".to_string()),
            ]
        );

        assert_eq!(active_line_index(&parsed, 9_999), None);
        assert_eq!(active_line_index(&parsed, 10_000), Some(0));
        assert_eq!(active_line_index(&parsed, 62_499), Some(1));
        assert_eq!(active_line_index(&parsed, 62_500), Some(2));
        assert_eq!(active_line_index(&parsed, 500_000), Some(3));
    }

    #[test]
    fn sanitizes_youtube_music_artist_and_title() {
        assert_eq!(sanitize_artist("Tame Impala - Topic"), "Tame Impala");
        assert_eq!(sanitize_artist("Daft Punk - TOPIC  "), "Daft Punk");
        assert_eq!(sanitize_artist("Radiohead"), "Radiohead");

        assert_eq!(
            sanitize_title("Let It Happen (Official Video)"),
            "Let It Happen"
        );
        assert_eq!(
            sanitize_title("Blinding Lights (Official Music Video) (Lyrics)"),
            "Blinding Lights"
        );
        assert_eq!(
            sanitize_title("Song Name [OFFICIAL VIDEO] (Official Audio)"),
            "Song Name"
        );
        assert_eq!(sanitize_title("Track - (lyrics)"), "Track");
    }

    #[test]
    fn url_encodes_utf8_and_reserved_chars() {
        assert_eq!(
            url_encode_query("L'Impératrice & Friends"),
            "L%27Imp%C3%A9ratrice%20%26%20Friends"
        );
        assert_eq!(
            build_lrclib_url("Daft Punk", "One More Time", 320),
            "https://lrclib.net/api/get?artist_name=Daft%20Punk&track_name=One%20More%20Time&duration=320"
        );
    }

    #[test]
    fn cache_evicts_oldest_beyond_50_and_persists_atomically() {
        let tmp = std::env::temp_dir().join("robi_lyrics_cache_test");
        let _ = fs::remove_dir_all(&tmp);

        let mut cache = LyricsCache::default();
        for i in 0..55u32 {
            cache.insert(format!("k{i}"), LyricsContent::Plain(format!("Line {i}")));
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_TRACKS);
        assert!(cache.get("k0").is_none());
        assert!(cache.get("k4").is_none());
        assert_eq!(
            cache.get("k5"),
            Some(&LyricsContent::Plain("Line 5".to_string()))
        );
        assert_eq!(
            cache.get("k54"),
            Some(&LyricsContent::Plain("Line 54".to_string()))
        );

        save_cache(&tmp, &cache).unwrap();
        let loaded = load_cache_or_default(&tmp);
        assert_eq!(loaded, cache);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn empty_artist_and_title_skip_fetch() {
        let mut st = LyricsState {
            smtc_generation: 1,
            ..Default::default()
        };
        let eff = st.apply_media_update(
            1,
            Some(MediaSnapshot {
                title: "  ".to_string(),
                artist: "".to_string(),
                duration_ms: 0,
                status: MediaPlaybackStatus::Playing,
                position_ms: 0,
                last_updated_unix_ms: None,
            }),
            Instant::now(),
            10_000,
        );
        assert!(!eff.needs_debounce);
        assert!(!st.is_playing());
        assert!(st.pending_fetch.is_none());
    }

    #[test]
    fn search_candidate_selection_guards_title_and_duration() {
        let payload = br#"[
            {"trackName":"Totally Other Song","artistName":"Daft Punk","duration":200.0,"syncedLyrics":"[00:01.00]Wrong"},
            {"trackName":"One More Time","artistName":"Daft Punk","duration":260.0,"syncedLyrics":"[00:01.00]Too far"},
            {"trackName":"One More Time","artistName":"Daft Punk","duration":205.0,"syncedLyrics":"[00:01.00]Right line"}
        ]"#;
        let picked =
            select_best_search_candidate(payload, "One More Time", "Daft Punk", 200_000).unwrap();
        assert_eq!(
            picked,
            LyricsContent::Synced(vec![(1_000, "Right line".to_string())])
        );

        // Wrong song with exact same duration is rejected.
        let wrong_only = br#"[
            {"trackName":"Random Unrelated Track","artistName":"Other","duration":200.0,"syncedLyrics":"[00:01.00]Nope"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(wrong_only, "One More Time", "Daft Punk", 200_000)
                .unwrap(),
            LyricsContent::NotFound
        );

        // Falls back to plainLyrics when no synced candidate matches.
        let plain_only = br#"[
            {"trackName":"One More Time (Official Audio)","artistName":"Daft Punk","duration":202.0,"plainLyrics":"\nCelebrate good times\nMore"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(plain_only, "One More Time", "Daft Punk", 200_000)
                .unwrap(),
            LyricsContent::Plain("Celebrate good times".to_string())
        );

        assert_eq!(
            select_best_search_candidate(b"[]", "One More Time", "Daft Punk", 200_000).unwrap(),
            LyricsContent::NotFound
        );
    }

    #[test]
    fn not_found_stays_in_session_memory_and_never_writes_cache() {
        let tmp = std::env::temp_dir().join("robi_lyrics_miss_test");
        let _ = fs::remove_dir_all(&tmp);

        let mut st = LyricsState {
            fetch_generation: 3,
            current_track_key: "a\u{1f}b".to_string(),
            ..Default::default()
        };
        assert!(st.apply_lyrics_fetched(
            3,
            "a\u{1f}b".to_string(),
            Ok(LyricsContent::NotFound),
            &tmp,
            Instant::now(),
        ));
        assert!(st.session_misses.contains("a\u{1f}b"));
        assert!(!lyrics_cache_path(&tmp).exists());

        // Legacy NotFound entries in disk cache are stripped on load.
        let mut legacy = LyricsCache::default();
        legacy.insert("old_miss".to_string(), LyricsContent::NotFound);
        legacy.insert(
            "hit".to_string(),
            LyricsContent::Plain("Keep me".to_string()),
        );
        save_cache(&tmp, &legacy).unwrap();
        let reloaded = load_cache_or_default(&tmp);
        assert!(reloaded.get("old_miss").is_none());
        assert_eq!(
            reloaded.get("hit"),
            Some(&LyricsContent::Plain("Keep me".to_string()))
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn split_artist_title_handles_dash_variants_and_preserves_hyphens() {
        assert_eq!(
            split_artist_title("KATSEYE - Animal"),
            Some(("KATSEYE", "Animal"))
        );
        assert_eq!(
            split_artist_title("Man I Need – Olivia Dean"),
            Some(("Man I Need", "Olivia Dean"))
        );
        assert_eq!(
            split_artist_title("Artist — Song Name"),
            Some(("Artist", "Song Name"))
        );
        assert_eq!(split_artist_title("Spider-Man"), None);
        assert_eq!(split_artist_title(" - Only Title"), None);
        assert_eq!(split_artist_title("Only Artist - "), None);
        assert_eq!(split_artist_title("Plain Title"), None);
    }

    #[test]
    fn matches_youtube_channel_uploads_normal_and_reversed() {
        // Case 1: "KATSEYE - Animal (Lyrics)" uploaded by "Vibe Music"
        let clean_title = sanitize_title("KATSEYE - Animal (Lyrics)");
        assert_eq!(clean_title, "KATSEYE - Animal");
        let (left, right) = split_artist_title(&clean_title).unwrap();
        assert_eq!((left, right), ("KATSEYE", "Animal"));
        let katseye_resp = br#"[
            {"trackName":"Other Track","artistName":"Vibe Music","duration":180.0,"syncedLyrics":"[00:01.00]Wrong"},
            {"trackName":"Animal","artistName":"KATSEYE","duration":182.0,"syncedLyrics":"[00:05.00]Like an animal"}
        ]"#;
        assert_eq!(
            select_best_search_candidate_pairs(
                katseye_resp,
                &[(right, left), (left, right), (&clean_title, "")],
                180_000
            )
            .unwrap(),
            LyricsContent::Synced(vec![(5_000, "Like an animal".to_string())])
        );

        // Case 2: Reversed "Man I Need - Olivia Dean (Lyrics)" uploaded by "Pizza Music"
        let rev_title = sanitize_title("Man I Need - Olivia Dean (Lyrics)");
        assert_eq!(rev_title, "Man I Need - Olivia Dean");
        let (rl, rr) = split_artist_title(&rev_title).unwrap();
        assert_eq!((rl, rr), ("Man I Need", "Olivia Dean"));
        let olivia_resp = br#"[
            {"trackName":"Man I Need","artistName":"Olivia Dean","duration":245.0,"syncedLyrics":"[00:01.00]Too far"},
            {"trackName":"Man I Need","artistName":"Olivia Dean","duration":198.0,"syncedLyrics":"[00:10.00]Talk to me"},
            {"trackName":"Unrelated Song","artistName":"Pizza Music","duration":195.0,"syncedLyrics":"[00:01.00]Nope"}
        ]"#;
        // Swapped structured attempt matches artist=rr ("Olivia Dean"), title=rl ("Man I Need").
        assert_eq!(
            select_best_search_candidate(olivia_resp, rl, rr, 195_000).unwrap(),
            LyricsContent::Synced(vec![(10_000, "Talk to me".to_string())])
        );
        // Final ?q= pair fallback also picks the right track and ignores the >20s mismatch.
        assert_eq!(
            select_best_search_candidate_pairs(
                olivia_resp,
                &[(rr, rl), (rl, rr), (&rev_title, "")],
                195_000
            )
            .unwrap(),
            LyricsContent::Synced(vec![(10_000, "Talk to me".to_string())])
        );
    }

    #[test]
    fn extract_primary_artist_splits_collab_separators_case_insensitively() {
        assert_eq!(
            extract_primary_artist("Shakira, Burna Boy & SPINALL"),
            "Shakira"
        );
        assert_eq!(extract_primary_artist("A & B, C"), "A");
        assert_eq!(extract_primary_artist("Artist FEAT. Guest"), "Artist");
        assert_eq!(extract_primary_artist("Artist ft. Guest"), "Artist");
        assert_eq!(extract_primary_artist("Artist Featuring Guest"), "Artist");
        assert_eq!(extract_primary_artist("Artist WITH Guest"), "Artist");
        assert_eq!(extract_primary_artist("Artist X Guest"), "Artist");
        assert_eq!(extract_primary_artist("Lil Nas X"), "Lil Nas X");
        assert_eq!(
            extract_primary_artist("L'Impératrice & Friends"),
            "L'Impératrice"
        );
        assert_eq!(extract_primary_artist("   "), "");
        assert_eq!(extract_primary_artist(", Leading"), ", Leading");
    }

    #[test]
    fn strip_version_tags_removes_parenthetical_and_bracket_suffixes() {
        assert_eq!(strip_version_tags("Dai Dai (SPINALL Remix)"), "Dai Dai");
        assert_eq!(strip_version_tags("Song (feat. X)"), "Song");
        assert_eq!(strip_version_tags("Song [Live]"), "Song");
        assert_eq!(strip_version_tags("Song (Acoustic)"), "Song");
        assert_eq!(
            strip_version_tags("Song (Live (Remastered)) [Deluxe]"),
            "Song"
        );
        assert_eq!(strip_version_tags("Track - (Acoustic)"), "Track");
        assert_eq!(strip_version_tags("(Everything I Do)"), "(Everything I Do)");
        assert_eq!(strip_version_tags("Plain Title"), "Plain Title");
    }

    #[test]
    fn collaboration_and_remix_fallback_scoring() {
        let primary_artist = extract_primary_artist("Shakira, Burna Boy & SPINALL");
        let base_title = strip_version_tags("Dai Dai (SPINALL Remix)");
        assert_eq!(primary_artist, "Shakira");
        assert_eq!(base_title, "Dai Dai");

        // Base track within 20s with syncedLyrics returns Synced.
        let synced_base = br#"[
            {"trackName":"Dai Dai","artistName":"Shakira","duration":185.0,"syncedLyrics":"[00:04.00]Dai dai rhythm"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(
                synced_base,
                "Dai Dai (SPINALL Remix)",
                "Shakira, Burna Boy & SPINALL",
                190_000
            )
            .unwrap(),
            LyricsContent::Synced(vec![(4_000, "Dai dai rhythm".to_string())])
        );

        // Plain-only base track returns Plain instead of NotFound.
        let plain_base = br#"[
            {"trackName":"Dai Dai","artistName":"Shakira","duration":185.0,"plainLyrics":"\nDai dai plain line\nSecond"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(plain_base, &base_title, primary_artist, 190_000).unwrap(),
            LyricsContent::Plain("Dai dai plain line".to_string())
        );

        // Duration diff > 20s with matching artist + base title degrades to Plain instead of NotFound or drifted Synced.
        let far_base = br#"[
            {"trackName":"Dai Dai","artistName":"Shakira","duration":240.0,"syncedLyrics":"[00:04.00]Synced line","plainLyrics":"Plain fallback line"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(far_base, &base_title, primary_artist, 190_000).unwrap(),
            LyricsContent::Plain("Plain fallback line".to_string())
        );

        // Wrong-artist >20s candidate and unrelated song are rejected.
        let reject_resp = br#"[
            {"trackName":"Dai Dai","artistName":"Unrelated Artist","duration":240.0,"syncedLyrics":"[00:01.00]Wrong artist"},
            {"trackName":"Hips Don't Lie","artistName":"Shakira","duration":190.0,"syncedLyrics":"[00:01.00]Wrong song"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(reject_resp, &base_title, primary_artist, 190_000)
                .unwrap(),
            LyricsContent::NotFound
        );

        // Remix candidate within 20s beats base track with >20s diff.
        let mixed_resp = br#"[
            {"trackName":"Dai Dai","artistName":"Shakira","duration":240.0,"syncedLyrics":"[00:04.00]Old base","plainLyrics":"Old plain"},
            {"trackName":"Dai Dai (SPINALL Remix)","artistName":"Shakira","duration":192.0,"syncedLyrics":"[00:02.00]Exact remix"}
        ]"#;
        assert_eq!(
            select_best_search_candidate(
                mixed_resp,
                "Dai Dai (SPINALL Remix)",
                "Shakira, Burna Boy & SPINALL",
                190_000
            )
            .unwrap(),
            LyricsContent::Synced(vec![(2_000, "Exact remix".to_string())])
        );
    }
}
