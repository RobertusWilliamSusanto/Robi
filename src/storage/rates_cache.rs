use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::atomic_write_json;

pub const RATES_CACHE_FILE_NAME: &str = "rates_cache.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CachedRate {
    pub date: String,
    pub base: String,
    pub quote: String,
    /// Exact decimal string parsed from RawValue (never f64).
    pub rate: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CachedCurrency {
    pub iso_code: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RatesCache {
    pub schema_version: u32,
    pub fetched_at_unix: u64,
    pub base: String,
    pub rates: Vec<CachedRate>,
    #[serde(default)]
    pub currencies: Vec<CachedCurrency>,
}

impl RatesCache {
    pub fn is_fresh(&self, now_unix: u64, ttl_minutes: u64, base: &str) -> bool {
        if !self.base.eq_ignore_ascii_case(base) || self.rates.is_empty() {
            return false;
        }
        let ttl_secs = ttl_minutes.saturating_mul(60);
        now_unix.saturating_sub(self.fetched_at_unix) < ttl_secs
    }

    pub fn rate_for(&self, quote: &str) -> Option<&CachedRate> {
        self.rates
            .iter()
            .find(|r| r.quote.eq_ignore_ascii_case(quote))
    }

    pub fn fixing_date(&self) -> Option<&str> {
        self.rates.first().map(|r| r.date.as_str())
    }
}

pub fn cache_path(dir: &Path) -> PathBuf {
    dir.join(RATES_CACHE_FILE_NAME)
}

pub fn load(dir: &Path) -> Option<RatesCache> {
    let bytes = fs::read(cache_path(dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn save(dir: &Path, cache: &RatesCache) -> Result<(), String> {
    atomic_write_json(&cache_path(dir), cache)
}
