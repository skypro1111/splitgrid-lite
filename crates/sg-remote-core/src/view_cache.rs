use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::protocol::{Item, ProducerState};
use crate::view_store::{ConnStatus, ViewState, item_key};

pub const VIEW_CACHE_VERSION: i32 = 1;
/// Items are kept for this many of the most recently opened sessions…
pub const VIEW_CACHE_MAX_SESSIONS: usize = 20;
/// …at most this many items each (the last ones).
pub const VIEW_CACHE_MAX_ITEMS: usize = 300;
/// Default serialized size limit (8 MiB); oldest opened sessions' items go first.
pub const VIEW_CACHE_MAX_BYTES: u32 = 8 * 1024 * 1024;
/// A window not seen online for this long (7 days in ms) is dropped.
pub const VIEW_CACHE_KEEP_OFFLINE_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;
/// How many opened sessions `note_opened` remembers.
pub const VIEW_CACHE_MAX_OPENED: usize = 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct CachedProducer {
    pub state: ProducerState,
    #[serde(rename = "lastOnline")]
    pub last_online: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct CachedSessionItems {
    #[serde(rename = "producerId")]
    pub producer_id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "openedAt")]
    pub opened_at: f64,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct ViewCache {
    pub v: i32,
    pub origin: String,
    #[serde(rename = "savedAt")]
    pub saved_at: f64,
    /// Sorted by producer id.
    pub producers: Vec<CachedProducer>,
    /// Newest opened first.
    pub items: Vec<CachedSessionItems>,
}

impl ViewCache {
    pub fn last_online_map(&self) -> HashMap<String, f64> {
        let mut map = HashMap::new();
        for p in &self.producers {
            map.entry(p.state.producer_id.clone())
                .and_modify(|cur: &mut f64| *cur = cur.max(p.last_online))
                .or_insert(p.last_online);
        }
        map
    }

    pub fn opened_map(&self) -> HashMap<String, f64> {
        let mut map = HashMap::new();
        for e in &self.items {
            let k = item_key(&e.producer_id, &e.session_id);
            map.entry(k)
                .and_modify(|cur: &mut f64| *cur = cur.max(e.opened_at))
                .or_insert(e.opened_at);
        }
        map
    }

    pub fn make(
        view: &ViewState,
        origin: String,
        last_online: &HashMap<String, f64>,
        opened: &HashMap<String, f64>,
        now: f64,
    ) -> Self {
        let mut sorted_producers: Vec<&ProducerState> = view.producers.values().collect();
        sorted_producers.sort_by(|a, b| a.producer_id.cmp(&b.producer_id));

        let mut producers = Vec::new();
        let mut kept: HashMap<String, HashSet<String>> = HashMap::new();

        for p in sorted_producers {
            let seen = if p.online && view.status == ConnStatus::Open {
                now
            } else {
                last_online.get(&p.producer_id).copied().unwrap_or(now)
            };
            if now - seen > VIEW_CACHE_KEEP_OFFLINE_MS {
                continue;
            }
            let sids: HashSet<String> = p.sessions.iter().map(|s| s.id.clone()).collect();
            kept.insert(p.producer_id.clone(), sids);
            producers.push(CachedProducer {
                state: p.clone(),
                last_online: seen,
            });
        }

        let mut opened_sorted: Vec<(&String, f64)> = opened.iter().map(|(k, &v)| (k, v)).collect();
        opened_sorted.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

        let mut items = Vec::new();
        for (k, at) in opened_sorted {
            if items.len() >= VIEW_CACHE_MAX_SESSIONS {
                break;
            }
            let Some((pid, sid)) = k.split_once('\n') else {
                continue;
            };
            if !kept.get(pid).is_some_and(|sids| sids.contains(sid)) {
                continue;
            }
            let Some(list) = view.items.get(k) else {
                continue;
            };
            if list.is_empty() {
                continue;
            }
            let skip = list.len().saturating_sub(VIEW_CACHE_MAX_ITEMS);
            items.push(CachedSessionItems {
                producer_id: pid.to_string(),
                session_id: sid.to_string(),
                opened_at: at,
                items: list[skip..].to_vec(),
            });
        }

        ViewCache {
            v: VIEW_CACHE_VERSION,
            origin,
            saved_at: now,
            producers,
            items,
        }
    }

    /// Serializes to JSON bytes capped at `max_bytes`, dropping oldest opened sessions' items first.
    /// Returns `None` if even the windows alone don't fit.
    pub fn encode(&self, max_bytes: usize) -> Option<Vec<u8>> {
        let mut c = self.clone();
        c.items.clear();
        let base = serde_json::to_vec(&c).ok()?;
        let mut sizes = Vec::with_capacity(self.items.len());
        for e in &self.items {
            let d = serde_json::to_vec(e).ok()?;
            sizes.push(d.len() + 1);
        }
        let mut n = self.items.len();
        let mut total = base.len() + sizes.iter().sum::<usize>();
        while n > 0 && total > max_bytes {
            n -= 1;
            total -= sizes[n];
        }
        c.items = self.items[..n].to_vec();
        let mut data = serde_json::to_vec(&c).ok()?;
        while data.len() > max_bytes && n > 0 {
            n -= 1;
            c.items.truncate(n);
            data = serde_json::to_vec(&c).ok()?;
        }
        if data.len() <= max_bytes { Some(data) } else { None }
    }

    /// Decodes a cache if it matches `VIEW_CACHE_VERSION` and `origin`; drops windows offline > 7 days and their items.
    pub fn decode(data: &[u8], origin: &str, now: f64) -> Option<Self> {
        let mut c: ViewCache = serde_json::from_slice(data).ok()?;
        if c.v != VIEW_CACHE_VERSION || c.origin != origin {
            return None;
        }
        c.producers.retain(|p| now - p.last_online <= VIEW_CACHE_KEEP_OFFLINE_MS);
        let pids: HashSet<&str> = c.producers.iter().map(|p| p.state.producer_id.as_str()).collect();
        c.items.retain(|i| pids.contains(i.producer_id.as_str()));
        Some(c)
    }

    pub fn note_opened(opened: &mut HashMap<String, f64>, key: String, now: f64) {
        opened.insert(key, now);
        if opened.len() <= VIEW_CACHE_MAX_OPENED {
            return;
        }
        let mut pairs: Vec<(String, f64)> = opened.drain().collect();
        pairs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        pairs.truncate(VIEW_CACHE_MAX_OPENED);
        for (k, v) in pairs {
            opened.insert(k, v);
        }
    }
}

#[uniffi::export]
pub fn view_cache_make(
    view: ViewState,
    origin: String,
    last_online: HashMap<String, f64>,
    opened: HashMap<String, f64>,
    now_ms: f64,
) -> ViewCache {
    ViewCache::make(&view, origin, &last_online, &opened, now_ms)
}

#[uniffi::export]
pub fn view_cache_encode(cache: ViewCache, max_bytes: Option<u32>) -> Option<Vec<u8>> {
    cache.encode(max_bytes.unwrap_or(VIEW_CACHE_MAX_BYTES) as usize)
}

#[uniffi::export]
pub fn view_cache_decode(data: Vec<u8>, origin: String, now_ms: f64) -> Option<ViewCache> {
    ViewCache::decode(&data, &origin, now_ms)
}

#[uniffi::export]
pub fn view_cache_last_online(cache: ViewCache) -> HashMap<String, f64> {
    cache.last_online_map()
}

#[uniffi::export]
pub fn view_cache_opened(cache: ViewCache) -> HashMap<String, f64> {
    cache.opened_map()
}

#[uniffi::export]
pub fn view_cache_note_opened(mut opened: HashMap<String, f64>, key: String, now_ms: f64) -> HashMap<String, f64> {
    ViewCache::note_opened(&mut opened, key, now_ms);
    opened
}

/// Debounce state for cache writes: saves `quiet` seconds after the last change,
/// but no later than `max_wait` seconds after the first unsaved change.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SaveDebounce {
    pub quiet: f64,
    pub max_wait: f64,
    pub first_change: Option<f64>,
    pub last_change: Option<f64>,
}

impl Default for SaveDebounce {
    fn default() -> Self {
        Self {
            quiet: 5.0,
            max_wait: 60.0,
            first_change: None,
            last_change: None,
        }
    }
}

#[uniffi::export]
pub fn save_debounce_new(quiet: f64, max_wait: f64) -> SaveDebounce {
    SaveDebounce {
        quiet,
        max_wait,
        first_change: None,
        last_change: None,
    }
}

#[uniffi::export]
pub fn save_debounce_changed(mut debounce: SaveDebounce, at_secs: f64) -> SaveDebounce {
    if debounce.first_change.is_none() {
        debounce.first_change = Some(at_secs);
    }
    debounce.last_change = Some(at_secs);
    debounce
}

#[uniffi::export]
pub fn save_debounce_deadline(debounce: SaveDebounce) -> Option<f64> {
    let first = debounce.first_change?;
    let last = debounce.last_change?;
    Some((last + debounce.quiet).min(first + debounce.max_wait))
}

#[uniffi::export]
pub fn save_debounce_saved(mut debounce: SaveDebounce) -> SaveDebounce {
    debounce.first_change = None;
    debounce.last_change = None;
    debounce
}
