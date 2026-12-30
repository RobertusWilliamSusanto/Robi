use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use serde::Deserialize;

use crate::storage::config::UpdatesConfig;
use crate::win32::http_winhttp::{http_request, HttpTimeouts};

use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/RobertusWilliamSusanto/Robi/releases/latest";
pub const ALLOWED_RELEASE_URL_PREFIX: &str =
    "https://github.com/RobertusWilliamSusanto/Robi/releases/";
pub const UPDATE_CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SemVer(u64, u64, u64);

fn parse_semver_part(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse::<u64>().ok()
}

fn parse_semver(raw: &str) -> Option<SemVer> {
    let body = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = body.split('.');
    let major = parse_semver_part(parts.next()?)?;
    let minor = parse_semver_part(parts.next()?)?;
    let patch = parse_semver_part(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some(SemVer(major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn is_valid_release_url(url: &str) -> bool {
    let Some(suffix) = url.strip_prefix(ALLOWED_RELEASE_URL_PREFIX) else {
        return false;
    };
    !suffix.is_empty()
        && !url.contains("..")
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '@')
}

pub fn should_auto_check(cfg: &UpdatesConfig, now_unix: u64) -> bool {
    cfg.check_enabled
        && (cfg.last_checked_unix == 0
            || now_unix.saturating_sub(cfg.last_checked_unix) >= UPDATE_CHECK_INTERVAL_SECS)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    Available(ReleaseInfo),
    UpToDate,
    NotFound,
    RateLimited,
    OfflineOrError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    Open,
    Dismiss,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

fn parse_latest_release(bytes: &[u8]) -> Option<ReleaseInfo> {
    let rel: GithubRelease = serde_json::from_slice(bytes).ok()?;
    if rel.draft || rel.prerelease {
        return None;
    }
    if parse_semver(&rel.tag_name).is_none() || !is_valid_release_url(&rel.html_url) {
        return None;
    }
    Some(ReleaseInfo {
        tag_name: rel.tag_name,
        html_url: rel.html_url,
    })
}

pub struct UpdaterState {
    pub latest: Option<ReleaseInfo>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    in_flight: bool,
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self {
            latest: None,
            generation: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            in_flight: false,
        }
    }
}

impl UpdaterState {
    pub fn visible_update(&self, dismissed_version: &str) -> Option<&ReleaseInfo> {
        self.latest
            .as_ref()
            .filter(|r| r.tag_name != dismissed_version)
    }

    pub fn start_check(&mut self, manual: bool, notifier: UiNotifier, queue: WorkerEventQueue) {
        self.cancel.store(true, Ordering::Release);
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.in_flight = true;

        thread::spawn(move || {
            let outcome = match http_request(
                "GET",
                GITHUB_LATEST_RELEASE_URL,
                &[("Accept", "application/vnd.github+json")],
                None,
                HttpTimeouts::UPDATE,
                &cancel,
            ) {
                Ok(resp) if resp.status == 200 => match parse_latest_release(&resp.body) {
                    Some(info) if is_newer_version(CURRENT_VERSION, &info.tag_name) => {
                        UpdateCheckOutcome::Available(info)
                    }
                    Some(_) => UpdateCheckOutcome::UpToDate,
                    None => UpdateCheckOutcome::OfflineOrError,
                },
                Ok(resp) if resp.status == 404 => UpdateCheckOutcome::NotFound,
                Ok(resp) if resp.status == 403 || resp.status == 429 => {
                    UpdateCheckOutcome::RateLimited
                }
                _ => UpdateCheckOutcome::OfflineOrError,
            };

            if !cancel.load(Ordering::Acquire) {
                queue.push(WorkerEvent::UpdateChecked {
                    generation,
                    manual,
                    outcome,
                });
                notifier.notify_worker_event();
            }
        });
    }

    pub fn cancel_inflight(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.in_flight = false;
    }

    pub fn apply_event(&mut self, event: WorkerEvent) -> Option<(bool, UpdateCheckOutcome)> {
        let WorkerEvent::UpdateChecked {
            generation,
            manual,
            outcome,
        } = event
        else {
            return None;
        };
        if generation != self.generation {
            return None;
        }
        self.in_flight = false;
        self.latest = match &outcome {
            UpdateCheckOutcome::Available(info) => Some(info.clone()),
            UpdateCheckOutcome::UpToDate | UpdateCheckOutcome::NotFound => None,
            UpdateCheckOutcome::RateLimited | UpdateCheckOutcome::OfflineOrError => {
                self.latest.clone()
            }
        };
        Some((manual, outcome))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_is_strict() {
        assert!(is_newer_version("0.3.1", "v0.3.2"));
        assert!(is_newer_version("0.9.9", "0.10.0"));
        assert!(is_newer_version("0.99.99", "v1.0.0"));
        assert!(!is_newer_version("0.3.1", "v0.3.1"));
        assert!(!is_newer_version("0.3.1", "v0.3.0"));
        assert!(!is_newer_version("0.3.1", "0.3.1-beta.1"));
        assert!(!is_newer_version("0.3.1", "0.3.2-rc.1"));
        assert!(!is_newer_version("0.3.1", "0.3.2+build.1"));
        assert!(!is_newer_version("0.3.1", "vv0.4.0"));
        assert!(!is_newer_version("0.3.1", "0.04.0"));
        assert!(!is_newer_version("0.3.1", "0.4"));
        assert!(!is_newer_version("0.3.1", "0.4.0.1"));
        assert!(!is_newer_version("0.3.1", " v0.4.0 "));
    }

    #[test]
    fn release_url_validation_rejects_untrusted_targets() {
        assert!(is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.3.2"
        ));
        assert!(is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/latest"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/"
        ));
        assert!(!is_valid_release_url(
            "http://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.3.2"
        ));
        assert!(!is_valid_release_url(
            "https://evil.example/RobertusWilliamSusanto/Robi/releases/tag/v0.3.2"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/../settings"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/tag\\v0.3.2"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.3.2\n"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.3.2 @evil"
        ));
        assert!(!is_valid_release_url(
            "https://github.com/RobertusWilliamSusanto/Robi/releases/@evil"
        ));
    }

    #[test]
    fn parse_latest_release_filters_drafts_prereleases_and_bad_fields() {
        let ok = br#"{"tag_name":"v0.4.0","html_url":"https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.4.0","draft":false,"prerelease":false}"#;
        let parsed = parse_latest_release(ok).unwrap();
        assert_eq!(parsed.tag_name, "v0.4.0");

        let draft = br#"{"tag_name":"v0.4.0","html_url":"https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.4.0","draft":true,"prerelease":false}"#;
        assert!(parse_latest_release(draft).is_none());

        let pre = br#"{"tag_name":"v0.4.0","html_url":"https://github.com/RobertusWilliamSusanto/Robi/releases/tag/v0.4.0","draft":false,"prerelease":true}"#;
        assert!(parse_latest_release(pre).is_none());

        let bad_url = br#"{"tag_name":"v0.4.0","html_url":"https://example.com/v0.4.0"}"#;
        assert!(parse_latest_release(bad_url).is_none());

        let bad_tag = br#"{"tag_name":"0.4.0-alpha","html_url":"https://github.com/RobertusWilliamSusanto/Robi/releases/tag/0.4.0-alpha"}"#;
        assert!(parse_latest_release(bad_tag).is_none());
    }

    #[test]
    fn auto_check_respects_enabled_flag_and_24h_interval() {
        let mut cfg = UpdatesConfig::default();
        assert!(should_auto_check(&cfg, 100));

        cfg.last_checked_unix = 1_000;
        assert!(!should_auto_check(
            &cfg,
            1_000 + UPDATE_CHECK_INTERVAL_SECS - 1
        ));
        assert!(should_auto_check(&cfg, 1_000 + UPDATE_CHECK_INTERVAL_SECS));
        // Clock skew backwards must not trigger spurious check.
        assert!(!should_auto_check(&cfg, 500));

        cfg.check_enabled = false;
        assert!(!should_auto_check(
            &cfg,
            1_000 + UPDATE_CHECK_INTERVAL_SECS * 2
        ));
    }
}
