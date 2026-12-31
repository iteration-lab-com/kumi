//! Zero-staleness, table-generation-invalidated, pre-compressed response cache for
//! statically verified public GET pages (`cache = true` or `cache = { until = "minute" | "hour" | "day" }`).
//!
//! Invariants:
//! - Every table read by any cached route gets a lock-free `AtomicU64` generation counter.
//! - Any committed write to a watched table (action, job, webhook, dashboard edit, or
//!   PostgreSQL LISTEN/NOTIFY from another process) bumps that table's generation in O(1)
//!   with zero lock contention and zero write amplification on unrelated tables.
//! - Before running a cache miss, the server snapshots the read-tables' generations (`pre_gens`);
//!   after rendering, the entry is stored ONLY if `post_gens == pre_gens`, eliminating the
//!   concurrent-write stale-population race.
//! - Entries store both raw and pre-compressed gzip bytes plus a strong ETag, bounded by
//!   `KUMI_RESPONSE_CACHE_MB` (default 16 MiB; `0` disables caching).
use crate::http::{Req, Resp};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

const SHARDS: usize = 16;

/// Who may hit a cached route, and whether entries are shared or isolated per actor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CacheScope {
    /// Public anonymous-only cache (`actor = "public"`, no session or auth header).
    Public,
    /// Shared across all authorized signed-in callers (`cache = { ..., shared = true }`).
    /// Empty slice = any signed-in actor (`actor = "user"`); non-empty = those roles only.
    Shared(&'static [&'static str]),
    /// Isolated per signed-in actor (`cache = { ..., per = "actor" }`).
    /// Empty slice = any signed-in actor (`actor = "user"`); non-empty = those roles only.
    PerActor(&'static [&'static str]),
}

/// Static cache declaration generated per cached route.
pub struct CacheSpec {
    pub script: &'static str,
    pub tables: &'static [&'static str],
    /// Time bucket size in seconds (`0` = no time-based invalidation; `60` = minute; `3600` = hour; `86400` = day).
    pub bucket_secs: u64,
    /// Optional IANA timezone for `day`/`midnight` rollover (`None` = UTC).
    pub tz: Option<&'static str>,
    pub scope: CacheScope,
}

struct RouteMeta {
    script: &'static str,
    table_indices: Vec<usize>,
    bucket_secs: u64,
    tz: Option<&'static str>,
    scope: CacheScope,
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct CacheKey {
    route_idx: usize,
    path: String,
    query: String,
    wants_json: bool,
    bucket: i64,
    actor_id: i64,
    actor_sub: String,
    actor_role: String,
}

impl CacheKey {
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn matches_ref(&self, route_idx: usize, path: &str, query: &str, wants_json: bool, bucket: i64, actor_id: i64, actor_sub: &str, actor_role: &str) -> bool {
        self.route_idx == route_idx
            && self.wants_json == wants_json
            && self.bucket == bucket
            && self.actor_id == actor_id
            && self.actor_role == actor_role
            && self.actor_sub == actor_sub
            && self.path == path
            && self.query == query
    }
}

fn hash_seed() -> u64 {
    static SEED: OnceLock<u64> = OnceLock::new();
    *SEED.get_or_init(|| crate::run::fresh_seed() ^ 0xcbf2_9ce4_8422_2325)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn key_hash(route_idx: usize, path: &str, query: &str, wants_json: bool, bucket: i64, actor_id: i64, actor_sub: &str, actor_role: &str) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut h = hash_seed() ^ (route_idx as u64);
    h = h.wrapping_mul(PRIME) ^ (bucket as u64);
    h = h.wrapping_mul(PRIME) ^ u64::from(wants_json);
    h = h.wrapping_mul(PRIME) ^ (actor_id as u64);
    for &b in path.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h ^= 0xff;
    h = h.wrapping_mul(PRIME);
    for &b in query.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h ^= 0xfe;
    h = h.wrapping_mul(PRIME);
    for &b in actor_sub.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h ^= 0xfd;
    h = h.wrapping_mul(PRIME);
    for &b in actor_role.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h
}

struct Entry {
    gens: Vec<u64>,
    ctype: &'static str,
    headers: Vec<(String, String)>,
    etag: String,
    etag_gzip: String,
    raw: Vec<u8>,
    can_gz: bool,
    gzip: OnceLock<Option<Vec<u8>>>,
    bytes: usize,
    private: bool,
}

impl Entry {
    fn gzip_bytes(&self) -> Option<&[u8]> {
        if !self.can_gz {
            return None;
        }
        self.gzip
            .get_or_init(|| {
                let z = crate::gzip::gzip(&self.raw);
                (z.len() < self.raw.len()).then_some(z)
            })
            .as_deref()
    }
}

#[derive(Default)]
struct Shard {
    buckets: HashMap<u64, Vec<(CacheKey, Arc<Entry>)>>,
    order: VecDeque<(u64, CacheKey)>,
    live_entries: usize,
    used_bytes: usize,
}

impl Shard {
    fn remove_key(&mut self, hash: u64, key: &CacheKey) -> usize {
        let mut freed = 0;
        let mut empty = false;
        if let Some(list) = self.buckets.get_mut(&hash) {
            if let Some(pos) = list.iter().position(|(k, _)| k == key) {
                let (_, old) = list.swap_remove(pos);
                freed = old.bytes;
                self.used_bytes = self.used_bytes.saturating_sub(freed);
                self.live_entries = self.live_entries.saturating_sub(1);
            }
            empty = list.is_empty();
        }
        if empty {
            self.buckets.remove(&hash);
        }
        freed
    }

    fn compact_order(&mut self) {
        let live = self.live_entries;
        if self.order.len() <= live.saturating_mul(2).saturating_add(64) {
            return;
        }
        // Keep only the newest queue entry for each currently live key so repeated invalidations
        // and updates cannot grow `order` without bound.
        let mut seen = std::collections::HashSet::with_capacity(live);
        let mut kept = VecDeque::with_capacity(live);
        while let Some((h, k)) = self.order.pop_back() {
            let exists = self.buckets.get(&h).is_some_and(|list| list.iter().any(|(lk, _)| lk == &k));
            if exists && seen.insert((h, k.clone())) {
                kept.push_front((h, k));
            }
        }
        self.order = kept;
    }

    fn evict_oldest(&mut self) -> usize {
        while let Some((h, k)) = self.order.pop_front() {
            let freed = self.remove_key(h, &k);
            if freed > 0 {
                return freed;
            }
        }
        let freed = self.used_bytes;
        self.buckets.clear();
        self.live_entries = 0;
        self.used_bytes = 0;
        freed
    }
}

/// SQLite's data_version is meaningful only on the same connection. Read it on
/// the server's writer so our own commits keep unrelated cached tables warm.
struct SqliteWatch {
    version: Box<dyn Fn() -> Option<(u64, i64)> + Send + Sync>,
    last_checked_ms: AtomicI64,
    known: Mutex<Option<(u64, i64)>>,
}

struct State {
    routes: Vec<RouteMeta>,
    tables: Vec<(&'static str, AtomicU64)>,
    max_bytes: usize,
    total_bytes: AtomicUsize,
    shards: [RwLock<Shard>; SHARDS],
    sqlite_watch: OnceLock<SqliteWatch>,
}

static STATE: OnceLock<State> = OnceLock::new();

/// Declare the app's cached routes at startup (called from generated `main.rs`).
pub fn declare(specs: &'static [CacheSpec]) {
    if specs.is_empty() {
        return;
    }
    let max_mb = crate::run::env_kumi("KUMI_RESPONSE_CACHE_MB").and_then(|v| v.parse::<usize>().ok()).unwrap_or(16);
    let max_bytes = max_mb.saturating_mul(1024 * 1024);
    let _ = STATE.set(State::new(specs, max_bytes));
}

impl State {
    fn new(specs: &'static [CacheSpec], max_bytes: usize) -> State {
        let mut table_names: Vec<&'static str> = Vec::new();
        for s in specs {
            for &t in s.tables {
                if !table_names.contains(&t) {
                    table_names.push(t);
                }
            }
        }
        table_names.sort_unstable();
        let mut routes: Vec<RouteMeta> = specs
            .iter()
            .map(|s| {
                let mut idxs: Vec<usize> = s.tables.iter().filter_map(|t| table_names.binary_search(t).ok()).collect();
                idxs.sort_unstable();
                idxs.dedup();
                RouteMeta { script: s.script, table_indices: idxs, bucket_secs: s.bucket_secs, tz: s.tz, scope: s.scope }
            })
            .collect();
        routes.sort_unstable_by_key(|r| r.script);
        let tables = table_names.into_iter().map(|t| (t, AtomicU64::new(0))).collect();
        State {
            routes,
            tables,
            max_bytes,
            total_bytes: AtomicUsize::new(0),
            shards: std::array::from_fn(|_| RwLock::new(Shard::default())),
            sqlite_watch: OnceLock::new(),
        }
    }

    fn check_external_sqlite(&self, now_ms: i64) {
        const INTERVAL_MS: i64 = 250;
        let Some(w) = self.sqlite_watch.get() else { return };
        let prev = w.last_checked_ms.load(Ordering::Relaxed);
        if now_ms >= prev && now_ms.saturating_sub(prev) < INTERVAL_MS {
            return;
        }
        if w.last_checked_ms.compare_exchange(prev, now_ms, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            return;
        }
        let mut known = w.known.lock().unwrap_or_else(|e| e.into_inner());
        let cur = (w.version)();
        // A busy or replaced writer cannot prove the snapshot is still valid.
        // Invalidate conservatively rather than queuing reads behind a write.
        if cur.is_none() || *known != cur {
            *known = cur;
            drop(known);
            for (_, g) in &self.tables {
                g.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    fn snapshot(&self, idxs: &[usize]) -> Vec<u64> {
        idxs.iter().map(|&i| self.tables[i].1.load(Ordering::Acquire)).collect()
    }

    fn matches(&self, idxs: &[usize], want: &[u64]) -> bool {
        idxs.iter().zip(want.iter()).all(|(&i, &g)| self.tables[i].1.load(Ordering::Acquire) == g)
    }

    fn bump(&self, topics: &[String]) {
        for topic in topics {
            // Row-scoped topics look like `table.col=val`; table-level topics are `table`.
            let table = topic.split_once('.').map_or(topic.as_str(), |(t, _)| t);
            if let Ok(idx) = self.tables.binary_search_by_key(&table, |(name, _)| *name) {
                self.tables[idx].1.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    fn lookup(&self, script: &str, req: &Req, actor: Option<&crate::run::Actor>, wants_json: bool, now_ms: i64) -> Option<Lookup> {
        if self.max_bytes == 0 || req.method != "GET" {
            return None;
        }
        let route_idx = self.routes.binary_search_by_key(&script, |r| r.script).ok()?;
        let meta = &self.routes[route_idx];
        let (actor_id, actor_sub, actor_role): (i64, &str, &str) = match meta.scope {
            CacheScope::Public => {
                if actor.is_some() || req.has_auth() {
                    return None;
                }
                (0, "", "")
            }
            CacheScope::Shared(roles) => {
                let a = actor?;
                if !roles.is_empty() && !roles.contains(&a.role.as_str()) {
                    return None;
                }
                (0, "", "")
            }
            CacheScope::PerActor(roles) => {
                let a = actor?;
                if !roles.is_empty() && !roles.contains(&a.role.as_str()) {
                    return None;
                }
                (a.id, a.sub.as_str(), a.role.as_str())
            }
        };
        // Two keys of one user are two callers: a page may show `cx.actor.key_id`. A subject
        // holds no control character, so the two parts cannot run into each other.
        let keyed = actor.filter(|_| matches!(meta.scope, CacheScope::PerActor(_))).and_then(|a| a.key_id.as_deref()).map(|k| format!("{actor_sub}\n{k}"));
        let actor_sub = keyed.as_deref().unwrap_or(actor_sub);
        self.check_external_sqlite(now_ms);
        let bucket = time_bucket(now_ms, meta.bucket_secs, meta.tz);
        let query = canonical_query(&req.query);
        let hash = key_hash(route_idx, &req.path, &query, wants_json, bucket, actor_id, actor_sub, actor_role);
        let shard_idx = (hash as usize) & (SHARDS - 1);

        let hit_entry: Option<Arc<Entry>> = {
            let shard = self.shards[shard_idx].read().unwrap_or_else(|e| e.into_inner());
            shard
                .buckets
                .get(&hash)
                .and_then(|list| list.iter().find(|(k, _)| k.matches_ref(route_idx, &req.path, &query, wants_json, bucket, actor_id, actor_sub, actor_role)))
                .filter(|(_, entry)| self.matches(&meta.table_indices, &entry.gens))
                .map(|(_, entry)| Arc::clone(entry))
        };
        if let Some(entry) = hit_entry {
            return Some(Lookup::Hit(build_hit_resp(&entry, req)));
        }
        let pre_gens = self.snapshot(&meta.table_indices);
        let key = CacheKey {
            route_idx,
            path: req.path.clone(),
            query: query.into_owned(),
            wants_json,
            bucket,
            actor_id,
            actor_sub: actor_sub.to_string(),
            actor_role: actor_role.to_string(),
        };
        Some(Lookup::Miss(CacheTicket { key, hash, pre_gens }))
    }

    fn store(&self, ticket: CacheTicket, req: &Req, resp: &mut Resp) {
        if self.max_bytes == 0 {
            return;
        }
        let meta = &self.routes[ticket.key.route_idx];
        let private = !matches!(meta.scope, CacheScope::Public);
        let etag = crate::etag::tag_of(&resp.body);
        let can_gz = (if private { crate::gzip::allows_private() } else { crate::gzip::on() })
            && resp.body.len() >= 256
            && crate::gzip::text(resp.ctype)
            && !resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-encoding"));
        let etag_gzip = if can_gz { format!("{}{}\"", etag.trim_end_matches('"'), crate::etag::GZIP_MARK) } else { String::new() };

        // Attach strong ETag (and serve 304 / lazily compressed gzip on the miss request too).
        let mut base_headers: Vec<(String, String)> =
            resp.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("etag") && !k.eq_ignore_ascii_case("vary")).cloned().collect();
        if private {
            if let Some((_, v)) = base_headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("cache-control")) {
                if v.to_ascii_lowercase().contains("public") {
                    *v = "private, no-cache".to_string();
                }
            } else {
                base_headers.push(("cache-control".into(), "private, no-cache".into()));
            }
        }
        let raw_bytes = std::mem::take(&mut resp.body);
        let raw_len = raw_bytes.len();
        let entry = Arc::new(Entry {
            gens: ticket.pre_gens.clone(),
            ctype: resp.ctype,
            headers: base_headers,
            etag,
            etag_gzip,
            raw: raw_bytes,
            can_gz,
            gzip: OnceLock::new(),
            // Account conservatively for both raw and lazy gzip buffer.
            bytes: raw_len
                + if can_gz { raw_len / 2 } else { 0 }
                + ticket.key.path.len()
                + ticket.key.query.len()
                + ticket.key.actor_sub.len()
                + ticket.key.actor_role.len()
                + 128,
            private,
        });
        let entry_bytes = entry.bytes;
        *resp = build_hit_resp(&entry, req);

        // Race-free check: only cache if NO read table changed while this render was in flight.
        if entry_bytes <= self.max_bytes && self.matches(&meta.table_indices, &ticket.pre_gens) {
            let shard_idx = (ticket.hash as usize) & (SHARDS - 1);
            {
                let mut shard = self.shards[shard_idx].write().unwrap_or_else(|e| e.into_inner());
                let old_freed = shard.remove_key(ticket.hash, &ticket.key);
                if old_freed > 0 {
                    self.total_bytes.fetch_sub(old_freed, Ordering::Relaxed);
                }
                while self.total_bytes.load(Ordering::Relaxed) + entry_bytes > self.max_bytes && shard.used_bytes > 0 {
                    let freed = shard.evict_oldest();
                    if freed == 0 {
                        break;
                    }
                    self.total_bytes.fetch_sub(freed, Ordering::Relaxed);
                }
                shard.used_bytes += entry_bytes;
                shard.live_entries += 1;
                shard.order.push_back((ticket.hash, ticket.key.clone()));
                shard.buckets.entry(ticket.hash).or_default().push((ticket.key, entry));
                shard.compact_order();
                self.total_bytes.fetch_add(entry_bytes, Ordering::Relaxed);
            }
            if self.total_bytes.load(Ordering::Relaxed) > self.max_bytes {
                for offset in 1..SHARDS {
                    if self.total_bytes.load(Ordering::Relaxed) <= self.max_bytes {
                        break;
                    }
                    let idx = (shard_idx + offset) & (SHARDS - 1);
                    let mut other = self.shards[idx].write().unwrap_or_else(|e| e.into_inner());
                    while self.total_bytes.load(Ordering::Relaxed) > self.max_bytes && other.used_bytes > 0 {
                        let freed = other.evict_oldest();
                        if freed == 0 {
                            break;
                        }
                        self.total_bytes.fetch_sub(freed, Ordering::Relaxed);
                    }
                }
            }
        }
    }
}

/// True when `table` is read by at least one cached route, so SQLite's `preupdate_hook`
/// always reports changes to it even when no SSE live streams are open.
pub fn is_cached_table(table: &str) -> bool {
    STATE.get().is_some_and(|s| s.tables.binary_search_by_key(&table, |(name, _)| *name).is_ok())
}

/// Check for external writes at most once per 250 ms, on cacheable reads only.
pub(crate) fn watch_sqlite(version: impl Fn() -> Option<(u64, i64)> + Send + Sync + 'static) {
    if let Some(s) = STATE.get() {
        let _ = s.sqlite_watch.set(SqliteWatch { version: Box::new(version), last_checked_ms: AtomicI64::new(i64::MIN), known: Mutex::new(None) });
    }
}

/// Bump the generation counter for every cached table named in `topics`.
pub fn bump_tables(topics: &[String]) {
    if let Some(s) = STATE.get() {
        s.bump(topics);
    }
}

/// Bump the generation counter for every cached table named in `tables` (used for in-process
/// invalidation under `[db] migrations = "external"`, where Kumi installs no DB triggers).
pub fn bump_tables_static(tables: &[&str]) {
    if let Some(s) = STATE.get() {
        for table in tables {
            if let Ok(idx) = s.tables.binary_search_by_key(table, |(name, _)| *name) {
                s.tables[idx].1.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

pub enum Lookup {
    Hit(Resp),
    Miss(CacheTicket),
}

pub struct CacheTicket {
    key: CacheKey,
    hash: u64,
    pre_gens: Vec<u64>,
}

pub fn lookup(script: &str, req: &Req, actor: Option<&crate::run::Actor>, wants_json: bool, now_ms: i64) -> Option<Lookup> {
    STATE.get()?.lookup(script, req, actor, wants_json, now_ms)
}

pub fn store(ticket: CacheTicket, req: &Req, resp: &mut Resp) {
    if let Some(s) = STATE.get() {
        s.store(ticket, req, resp);
    }
}

fn time_bucket(now_ms: i64, bucket_secs: u64, tz: Option<&str>) -> i64 {
    if bucket_secs == 0 {
        return 0;
    }
    if bucket_secs == 86400
        && let Some(tz_name) = tz
        && let Some(local) = crate::time::DateTime::from_ms(now_ms).in_tz(tz_name)
    {
        let d = local.date();
        return d.year() * 10_000 + d.month() * 100 + d.day();
    }
    let ms = (bucket_secs as i64).saturating_mul(1000);
    now_ms.div_euclid(ms)
}

fn canonical_query(q: &str) -> Cow<'_, str> {
    if q.is_empty() || !q.contains('&') {
        return Cow::Borrowed(q);
    }
    let mut sorted = true;
    let mut prev: Option<&str> = None;
    for part in q.split('&') {
        if part.is_empty() || prev.is_some_and(|p| p > part) {
            sorted = false;
            break;
        }
        prev = Some(part);
    }
    if sorted {
        return Cow::Borrowed(q);
    }
    let mut parts: Vec<&str> = q.split('&').filter(|p| !p.is_empty()).collect();
    parts.sort_unstable();
    Cow::Owned(parts.join("&"))
}

fn build_hit_resp(entry: &Entry, req: &Req) -> Resp {
    let mut headers = Vec::with_capacity(entry.headers.len() + 3);
    headers.extend(entry.headers.iter().cloned());
    let wants_gz = entry.can_gz && req.header("accept-encoding").is_some_and(crate::gzip::accepted);
    let gz = if wants_gz { entry.gzip_bytes() } else { None };
    let has_gz_vary = entry.can_gz;
    match (entry.private, has_gz_vary) {
        (true, true) => headers.push(("vary".into(), "accept-encoding, cookie, authorization".into())),
        (true, false) => headers.push(("vary".into(), "cookie, authorization".into())),
        (false, true) => headers.push(("vary".into(), "accept-encoding".into())),
        (false, false) => {}
    }
    if let Some(inm) = req.header("if-none-match")
        && crate::etag::named(inm, &entry.etag)
    {
        headers.push(("etag".into(), entry.etag.clone()));
        return Resp { status: 304, ctype: entry.ctype, body: Vec::new(), headers };
    }
    if let Some(gz) = gz {
        headers.push(("etag".into(), entry.etag_gzip.clone()));
        headers.push(("content-encoding".into(), "gzip".into()));
        return Resp { status: 200, ctype: entry.ctype, body: gz.to_vec(), headers };
    }
    headers.push(("etag".into(), entry.etag.clone()));
    Resp { status: 200, ctype: entry.ctype, body: entry.raw.clone(), headers }
}

/// Verify a cached page's full cache roundtrip in isolation (used by `[[example]]` `cache_hit`):
/// 1. Signed-in callers bypass the response cache (`Ok(false)`).
/// 2. Anonymous callers miss on the first request, store with strong ETag + optional gzip,
///    hit on the second request with bytes identical to `second_body` (proving deterministic
///    rendering), and receive `304 Not Modified` on `If-None-Match`.
#[allow(clippy::too_many_arguments)]
pub fn verify_roundtrip(
    bucket_secs: u64,
    tz: Option<&str>,
    now_ms: i64,
    first_body: &[u8],
    second_body: &[u8],
    ctype: &'static str,
    signed_in: bool,
    shared: bool,
) -> Result<bool, String> {
    if (!shared && signed_in) || (shared && !signed_in) {
        return Ok(false);
    }
    let _ = time_bucket(now_ms, bucket_secs, tz);
    static SINGLE: &[CacheSpec] = &[CacheSpec { script: "page", tables: &[], bucket_secs: 0, tz: None, scope: CacheScope::Public }];
    let state = State::new(SINGLE, 64 * 1024 * 1024);
    let req = Req::test("GET", "/", "");
    let Lookup::Miss(ticket) = state.lookup("page", &req, None, false, now_ms).ok_or_else(|| "cache lookup disabled".to_string())? else {
        return Err("expected first request to miss an empty cache".to_string());
    };
    let mut resp = Resp { status: 200, ctype, body: first_body.to_vec(), headers: Vec::new() };
    state.store(ticket, &req, &mut resp);
    let etag =
        resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("etag")).map(|(_, v)| v.clone()).ok_or_else(|| "cached response missing ETag".to_string())?;
    let Lookup::Hit(hit) = state.lookup("page", &req, None, false, now_ms).ok_or_else(|| "cache lookup disabled".to_string())? else {
        return Err("second request did not hit the response cache".to_string());
    };
    if hit.body.as_slice() != second_body {
        return Err(format!(
            "cached response bytes ({} bytes) differ from a fresh render ({} bytes): a cached page must render deterministically for the same database and clock",
            hit.body.len(),
            second_body.len()
        ));
    }
    let mut cond = Req::test("GET", "/", "");
    cond.headers.push(("if-none-match".to_string(), etag));
    match state.lookup("page", &cond, None, false, now_ms) {
        Some(Lookup::Hit(r304)) if r304.status == 304 && r304.body.is_empty() => Ok(true),
        _ => Err("conditional GET with cached ETag did not return 304 Not Modified".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(path: &str, query: &str, headers: &[(&str, &str)]) -> Req {
        let mut r = Req::test("GET", path, query);
        r.headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        r
    }

    #[test]
    fn table_generation_invalidation_etag_gzip_and_race_safety() {
        static SPECS: &[CacheSpec] = &[
            CacheSpec { script: "site/home", tables: &["webinars", "providers"], bucket_secs: 0, tz: None, scope: CacheScope::Public },
            CacheSpec { script: "site/today", tables: &["webinars"], bucket_secs: 60, tz: None, scope: CacheScope::Public },
        ];
        // Copenhagen (CET = UTC+1 in winter): 2026-12-10T22:59:59Z is 23:59:59 local (Dec 10);
        // 2 seconds later (23:00:01Z) is 00:00:01 local (Dec 11) -> distinct bucket!
        let before_cph_midnight = crate::time::DateTime::parse("2026-12-10T22:59:59Z").unwrap().ms();
        let after_cph_midnight = before_cph_midnight + 2_000;
        assert_ne!(time_bucket(before_cph_midnight, 86400, Some("Europe/Copenhagen")), time_bucket(after_cph_midnight, 86400, Some("Europe/Copenhagen")));
        assert_eq!(time_bucket(before_cph_midnight, 86400, None), time_bucket(after_cph_midnight, 86400, None));
        let state = State::new(SPECS, 1024 * 1024);
        let r = req("/", "b=2&a=1", &[("accept-encoding", "gzip")]);
        let r_same = req("/", "a=1&b=2", &[("accept-encoding", "gzip")]);

        // Miss -> render -> store
        let Lookup::Miss(ticket) = state.lookup("site/home", &r, None, false, 1_000_000).unwrap() else { panic!("expected miss") };
        let body = format!("<html><body>{}</body></html>", "Hello Kumi cache! ".repeat(40));
        let mut resp = Resp { status: 200, ctype: "text/html; charset=utf-8", body: body.as_bytes().to_vec(), headers: vec![] };
        state.store(ticket, &r, &mut resp);
        assert_eq!(resp.status, 200);
        assert!(resp.headers.iter().any(|(k, v)| k == "content-encoding" && v == "gzip"));
        let etag = resp.headers.iter().find(|(k, _)| k == "etag").unwrap().1.clone();

        // Hit with reordered query params returns pre-compressed gzip
        let Lookup::Hit(hit) = state.lookup("site/home", &r_same, None, false, 1_000_000).unwrap() else { panic!("expected hit") };
        assert_eq!(hit.status, 200);
        assert_eq!(hit.body, resp.body);

        // Conditional GET returns 304 Not Modified
        let r304 = req("/", "a=1&b=2", &[("if-none-match", &etag)]);
        let Lookup::Hit(hit304) = state.lookup("site/home", &r304, None, false, 1_000_000).unwrap() else { panic!("expected 304 hit") };
        assert_eq!(hit304.status, 304);
        assert!(hit304.body.is_empty());

        // Bumping an UNRELATED table keeps the entry warm
        state.bump(&["analytics_events".into()]);
        assert!(matches!(state.lookup("site/home", &r, None, false, 1_000_000), Some(Lookup::Hit(_))));

        // Bumping a READ table invalidates immediately (zero staleness)
        state.bump(&["webinars.id=42".into()]);
        let Lookup::Miss(t2) = state.lookup("site/home", &r, None, false, 1_000_000).unwrap() else { panic!("expected miss after write") };

        // Concurrent write while render is in flight prevents stale cache population
        state.bump(&["providers".into()]);
        let mut stale = Resp { status: 200, ctype: "text/html; charset=utf-8", body: b"stale".to_vec(), headers: vec![] };
        state.store(t2, &r, &mut stale);
        assert!(matches!(state.lookup("site/home", &r, None, false, 1_000_000), Some(Lookup::Miss(_))));

        // Time bucket invalidation on bucket rollover
        let r_today = req("/today", "", &[]);
        let Lookup::Miss(tt) = state.lookup("site/today", &r_today, None, false, 60_000).unwrap() else { panic!() };
        let mut rt = Resp { status: 200, ctype: "text/html; charset=utf-8", body: b"min-1".to_vec(), headers: vec![] };
        state.store(tt, &r_today, &mut rt);
        assert!(matches!(state.lookup("site/today", &r_today, None, false, 119_999), Some(Lookup::Hit(_))));
        assert!(matches!(state.lookup("site/today", &r_today, None, false, 120_000), Some(Lookup::Miss(_))));

        // Repeatedly invalidating and re-storing the same key must not leak entries in `shard.order`.
        for _ in 0..200 {
            state.bump(&["webinars".into()]);
            let Lookup::Miss(t) = state.lookup("site/home", &r, None, false, 1_000_000).unwrap() else { panic!() };
            let mut rep = Resp { status: 200, ctype: "text/html; charset=utf-8", body: b"fresh".to_vec(), headers: vec![] };
            state.store(t, &r, &mut rep);
        }
        let max_order = state.shards.iter().map(|s| s.read().unwrap().order.len()).max().unwrap_or(0);
        assert!(max_order <= 80, "shard.order leaked stale entries: {max_order}");
    }
}
