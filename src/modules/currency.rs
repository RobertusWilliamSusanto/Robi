use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::storage::rates_cache::{self, CachedCurrency, CachedRate, RatesCache};
use crate::win32::http_winhttp::{http_request, HttpTimeouts};

use super::{UiNotifier, WorkerEvent, WorkerEventQueue};

pub const FRANKFURTER_V2_BASE: &str = "https://api.frankfurter.dev/v2";
pub const REFRESH_COOLDOWN_SECS: u64 = 5;
pub const CURRENCY_CHOICES: &[&str] = &["USD", "IDR", "EUR", "JPY", "GBP", "SGD", "AUD", "KRW"];

const MAX_DECIMAL_SCALE: u32 = 8;

/// Exact fixed-point decimal avoiding binary floating-point rounding drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decimal {
    pub scaled: i128,
    pub scale: u32,
}

impl Decimal {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        let cleaned: String = raw
            .trim()
            .chars()
            .filter(|&c| c != ',' && c != '_')
            .collect();
        if cleaned.is_empty() {
            return Err("Empty number");
        }
        let (neg, body) = if let Some(r) = cleaned.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = cleaned.strip_prefix('+') {
            (false, r)
        } else {
            (false, cleaned.as_str())
        };
        if body.is_empty() {
            return Err("Invalid number");
        }

        let (int_part, frac_part) = match body.split_once('.') {
            Some((a, b)) => {
                if b.contains('.') {
                    return Err("Multiple decimal points");
                }
                (a, b)
            }
            None => (body, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return Err("Invalid number");
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("Invalid digit");
        }

        let mut value: i128 = 0;
        let mut scale: u32 = 0;
        for b in int_part.bytes() {
            value = value
                .checked_mul(10)
                .and_then(|v| v.checked_add((b - b'0') as i128))
                .ok_or("Number overflow")?;
        }
        for b in frac_part.bytes() {
            if scale >= MAX_DECIMAL_SCALE {
                break;
            }
            value = value
                .checked_mul(10)
                .and_then(|v| v.checked_add((b - b'0') as i128))
                .ok_or("Number overflow")?;
            scale += 1;
        }
        if neg {
            value = value.checked_neg().ok_or("Number overflow")?;
        }
        Ok(Self {
            scaled: value,
            scale,
        })
    }

    pub fn checked_mul(self, rhs: Self) -> Result<Self, &'static str> {
        let mut scaled = self
            .scaled
            .checked_mul(rhs.scaled)
            .ok_or("Amount too large")?;
        let mut scale = self.scale.saturating_add(rhs.scale);
        while scale > MAX_DECIMAL_SCALE {
            let rem = scaled % 10;
            scaled /= 10;
            if rem.abs() >= 5 {
                scaled += if scaled >= 0 { 1 } else { -1 };
            }
            scale -= 1;
        }
        Ok(Self { scaled, scale })
    }

    pub fn format_currency(self, code: &str) -> String {
        let neg = self.scaled < 0;
        let abs = self.scaled.unsigned_abs();
        let divisor = 10u128.pow(self.scale);
        let int_val = abs / divisor;
        let frac_raw = abs % divisor;

        // Round half-up to 2 decimal places (or 4 for small non-zero results < 1.00).
        let display_places = if int_val == 0 && frac_raw != 0 && self.scale > 2 {
            4u32.min(self.scale)
        } else {
            2u32
        };

        let (r_int, r_frac) = round_to_places(int_val, frac_raw, self.scale, display_places);
        let int_str = format_with_commas(r_int);
        let sign = if neg && (r_int != 0 || r_frac != 0) {
            "-"
        } else {
            ""
        };
        if display_places == 0 {
            format!("{sign}{int_str} {code}")
        } else {
            format!(
                "{sign}{int_str}.{r_frac:0>width$} {code}",
                width = display_places as usize
            )
        }
    }
}

fn round_to_places(int_val: u128, frac_raw: u128, scale: u32, places: u32) -> (u128, u128) {
    if scale == places {
        return (int_val, frac_raw);
    }
    if scale < places {
        let mult = 10u128.pow(places - scale);
        return (int_val, frac_raw.saturating_mul(mult));
    }
    let shrink = 10u128.pow(scale - places);
    let mut rounded = frac_raw / shrink;
    if frac_raw % shrink >= shrink / 2 {
        rounded += 1;
    }
    let limit = 10u128.pow(places);
    if rounded >= limit {
        (int_val + 1, 0)
    } else {
        (int_val, rounded)
    }
}

fn format_with_commas(n: u128) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[derive(Deserialize)]
struct RawRateObj {
    date: String,
    base: String,
    quote: String,
    rate: Box<RawValue>,
}

pub fn parse_v2_rates_json(bytes: &[u8]) -> Result<Vec<CachedRate>, String> {
    let raw: Vec<RawRateObj> =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid rates JSON: {e}"))?;
    raw.into_iter().map(convert_raw_rate).collect()
}

#[cfg(test)]
pub fn parse_v2_single_rate_json(bytes: &[u8]) -> Result<CachedRate, String> {
    let raw: RawRateObj =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid rate JSON: {e}"))?;
    convert_raw_rate(raw)
}

fn convert_raw_rate(raw: RawRateObj) -> Result<CachedRate, String> {
    let token = raw.rate.get().trim().trim_matches('"');
    let _ = Decimal::parse(token).map_err(|_| "Invalid rate number.".to_string())?;
    Ok(CachedRate {
        date: raw.date,
        base: raw.base,
        quote: raw.quote,
        rate: token.to_string(),
    })
}

pub fn parse_v2_currencies_json(bytes: &[u8]) -> Result<Vec<CachedCurrency>, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("Invalid currencies JSON: {e}"))
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct CurrencyState {
    pub base: String,
    pub quote: String,
    pub pinned_quotes: Vec<String>,
    pub ttl_minutes: u64,
    pub amount_text: String,
    pub cache: Option<RatesCache>,
    pub cache_loaded: bool,
    pub offline_cached: bool,
    pub loading: bool,
    pub status_msg: Option<String>,
    pub last_refresh: Option<Instant>,
    pub generation: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl Default for CurrencyState {
    fn default() -> Self {
        Self {
            base: "USD".to_string(),
            quote: "IDR".to_string(),
            pinned_quotes: vec!["IDR".to_string(), "EUR".to_string(), "JPY".to_string()],
            ttl_minutes: 60,
            amount_text: "1".to_string(),
            cache: None,
            cache_loaded: false,
            offline_cached: false,
            loading: false,
            status_msg: None,
            last_refresh: None,
            generation: 0,
            cancel: None,
        }
    }
}

impl CurrencyState {
    pub fn from_config(cfg: &crate::storage::config::CurrencyConfig) -> Self {
        Self {
            base: cfg.base.clone(),
            quote: cfg.quote.clone(),
            pinned_quotes: if cfg.pinned_quotes.is_empty() {
                vec!["IDR".to_string(), "EUR".to_string(), "JPY".to_string()]
            } else {
                cfg.pinned_quotes.clone()
            },
            ttl_minutes: cfg.cache_ttl_minutes.max(1),
            ..Default::default()
        }
    }

    pub fn open_tab(
        &mut self,
        storage_dir: PathBuf,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
        now_unix: u64,
    ) {
        if !self.cache_loaded {
            self.cache = rates_cache::load(&storage_dir);
            self.cache_loaded = true;
        }
        let fresh = self
            .cache
            .as_ref()
            .is_some_and(|c| c.is_fresh(now_unix, self.ttl_minutes, &self.base));
        if fresh {
            self.offline_cached = false;
            self.status_msg = None;
            return;
        }
        self.spawn_fetch(storage_dir, notifier, queue, now_unix);
    }

    pub fn manual_refresh(
        &mut self,
        storage_dir: PathBuf,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
        now: Instant,
        now_unix: u64,
    ) -> bool {
        if let Some(last) = self.last_refresh {
            if now.duration_since(last).as_secs() < REFRESH_COOLDOWN_SECS {
                self.status_msg = Some("Wait a moment before refreshing.".to_string());
                return false;
            }
        }
        self.last_refresh = Some(now);
        self.spawn_fetch(storage_dir, notifier, queue, now_unix);
        true
    }

    pub fn swap_currencies(
        &mut self,
        storage_dir: PathBuf,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
        now_unix: u64,
    ) {
        std::mem::swap(&mut self.base, &mut self.quote);
        self.open_tab(storage_dir, notifier, queue, now_unix);
    }

    pub fn cycle_base(
        &mut self,
        storage_dir: PathBuf,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
        now_unix: u64,
    ) {
        self.base = next_currency_code(&self.base, &self.quote);
        self.open_tab(storage_dir, notifier, queue, now_unix);
    }

    pub fn cycle_quote(
        &mut self,
        storage_dir: PathBuf,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
        now_unix: u64,
    ) {
        self.quote = next_currency_code(&self.quote, &self.base);
        let has_quote = self.cache.as_ref().is_some_and(|c| {
            c.base.eq_ignore_ascii_case(&self.base) && c.rate_for(&self.quote).is_some()
        });
        if !has_quote {
            self.spawn_fetch(storage_dir, notifier, queue, now_unix);
        }
    }

    pub fn set_amount_text(&mut self, text: &str) {
        self.amount_text = text.to_string();
    }

    pub fn converted_display(&self) -> String {
        let Ok(amount) = Decimal::parse(&self.amount_text) else {
            return "--".to_string();
        };
        let Some(cache) = &self.cache else {
            return "--".to_string();
        };
        let Some(entry) = cache.rate_for(&self.quote) else {
            return "--".to_string();
        };
        let Ok(rate) = Decimal::parse(&entry.rate) else {
            return "--".to_string();
        };
        match amount.checked_mul(rate) {
            Ok(prod) => prod.format_currency(&self.quote),
            Err(_) => "Overflow".to_string(),
        }
    }

    pub fn quote_previews(&self) -> Vec<(String, String)> {
        let Ok(amount) = Decimal::parse(&self.amount_text) else {
            return Vec::new();
        };
        let Some(cache) = &self.cache else {
            return Vec::new();
        };
        self.pinned_quotes
            .iter()
            .take(3)
            .filter_map(|code| {
                let entry = cache.rate_for(code)?;
                let rate = Decimal::parse(&entry.rate).ok()?;
                let prod = amount.checked_mul(rate).ok()?;
                Some((code.clone(), prod.format_currency(code)))
            })
            .collect()
    }

    pub fn cancel_inflight(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.loading = false;
    }

    pub fn apply_event(&mut self, event: WorkerEvent) -> bool {
        let WorkerEvent::CurrencyFetched { generation, result } = event else {
            return false;
        };
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok(cache) => {
                self.cache = Some(cache);
                self.offline_cached = false;
                self.status_msg = None;
            }
            Err(msg) => {
                if self.cache.is_some() {
                    self.offline_cached = true;
                    self.status_msg = None;
                } else {
                    self.offline_cached = false;
                    self.status_msg = Some(msg);
                }
            }
        }
        true
    }

    fn spawn_fetch(
        &mut self,
        storage_dir: PathBuf,
        notifier: UiNotifier,
        queue: WorkerEventQueue,
        now_unix: u64,
    ) {
        self.cancel_inflight();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.cancel = Some(cancel);
        self.loading = true;
        self.status_msg = None;

        let base = self.base.clone();
        let mut quotes: Vec<String> = self.pinned_quotes.clone();
        if !quotes.iter().any(|q| q.eq_ignore_ascii_case(&self.quote)) {
            quotes.push(self.quote.clone());
        }
        quotes.retain(|q| !q.eq_ignore_ascii_case(&base));
        let quotes_param = quotes.join(",");
        let need_currencies = self.cache.as_ref().is_none_or(|c| c.currencies.is_empty());
        let existing_currencies = self
            .cache
            .as_ref()
            .map(|c| c.currencies.clone())
            .unwrap_or_default();

        thread::spawn(move || {
            let res = (|| {
                let url = format!("{FRANKFURTER_V2_BASE}/rates?base={base}&quotes={quotes_param}");
                let resp = http_request(
                    "GET",
                    &url,
                    &[],
                    None,
                    HttpTimeouts::CURRENCY,
                    &cancel_worker,
                )?;
                if resp.status != 200 {
                    return Err(format!("Rate API returned HTTP {}.", resp.status));
                }
                let rates = parse_v2_rates_json(&resp.body)?;
                let currencies = if need_currencies {
                    let c_url = format!("{FRANKFURTER_V2_BASE}/currencies");
                    match http_request(
                        "GET",
                        &c_url,
                        &[],
                        None,
                        HttpTimeouts::CURRENCY,
                        &cancel_worker,
                    ) {
                        Ok(cr) if cr.status == 200 => {
                            parse_v2_currencies_json(&cr.body).unwrap_or(existing_currencies)
                        }
                        _ => existing_currencies,
                    }
                } else {
                    existing_currencies
                };
                let cache = RatesCache {
                    schema_version: 1,
                    fetched_at_unix: now_unix,
                    base,
                    rates,
                    currencies,
                };
                let _ = rates_cache::save(&storage_dir, &cache);
                Ok(cache)
            })();

            queue.push(WorkerEvent::CurrencyFetched {
                generation: gen,
                result: res,
            });
            notifier.notify_worker_event();
        });
    }
}

fn next_currency_code(current: &str, skip: &str) -> String {
    let idx = CURRENCY_CHOICES
        .iter()
        .position(|c| c.eq_ignore_ascii_case(current))
        .unwrap_or(0);
    for step in 1..=CURRENCY_CHOICES.len() {
        let candidate = CURRENCY_CHOICES[(idx + step) % CURRENCY_CHOICES.len()];
        if !candidate.eq_ignore_ascii_case(skip) {
            return candidate.to_string();
        }
    }
    current.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_parsing_mul_formatting_and_overflow() {
        let amount = Decimal::parse("12.50").unwrap();
        let rate = Decimal::parse("16240.25").unwrap();
        let prod = amount.checked_mul(rate).unwrap();
        assert_eq!(prod.format_currency("IDR"), "203,003.13 IDR");

        // Small sub-1 result keeps 4 decimal places.
        let one = Decimal::parse("1").unwrap();
        let small = Decimal::parse("0.00615").unwrap();
        assert_eq!(
            one.checked_mul(small).unwrap().format_currency("USD"),
            "0.0062 USD"
        );

        // Comma thousands separator accepted in user input.
        assert_eq!(Decimal::parse("1,000.5").unwrap().scaled, 10005);

        // Overflow safety on extreme inputs.
        let huge = Decimal::parse("9999999999999999999999999").unwrap();
        assert!(huge.checked_mul(huge).is_err());
    }

    #[test]
    fn parses_frankfurter_v2_payloads_and_ttl() {
        let multi = br#"[
            {"date":"2026-12-22","base":"USD","quote":"IDR","rate":16240.0},
            {"date":"2026-12-22","base":"USD","quote":"EUR","rate":0.9185}
        ]"#;
        let rates = parse_v2_rates_json(multi).unwrap();
        assert_eq!(rates.len(), 2);
        assert_eq!(rates[0].rate, "16240.0");

        let single = br#"{"date":"2026-12-22","base":"USD","quote":"JPY","rate":154.3}"#;
        let one = parse_v2_single_rate_json(single).unwrap();
        assert_eq!(one.quote, "JPY");
        assert_eq!(one.rate, "154.3");

        let cur = br#"[{"iso_code":"USD","name":"United States Dollar"}]"#;
        let list = parse_v2_currencies_json(cur).unwrap();
        assert_eq!(list[0].iso_code, "USD");

        let cache = RatesCache {
            schema_version: 1,
            fetched_at_unix: 10_000,
            base: "USD".into(),
            rates,
            currencies: list,
        };
        assert!(cache.is_fresh(10_000 + 3599, 60, "USD"));
        assert!(!cache.is_fresh(10_000 + 3600, 60, "USD"));
        assert!(!cache.is_fresh(10_000 + 10, 60, "EUR"));

        // Offline fallback keeps cached rates usable and sets offline badge flag.
        let mut st = CurrencyState {
            cache: Some(cache),
            cache_loaded: true,
            generation: 7,
            ..Default::default()
        };
        st.apply_event(WorkerEvent::CurrencyFetched {
            generation: 7,
            result: Err("Network unreachable.".into()),
        });
        assert!(st.offline_cached);
        assert_eq!(st.converted_display(), "16,240.00 IDR");
    }
}
