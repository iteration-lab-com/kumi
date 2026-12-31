//! Rate limits: `limit = "10/minute per actor"` on a script.
//!
//! A fixed window per script and caller, counted in memory in this process. A call over the
//! limit is answered `429` with `Retry-After` and the error `rate_limited` before anything
//! of the script runs: no input is read, no database connection is taken.
//!
//! What that means with several server processes: each counts on its own, so the limit a
//! caller meets is the declared one times the number of processes they reach, and a restart
//! forgets every count. It bounds what one caller can cost; it is not a quota to bill by.
use crate::db::{Conn, DbError, Val};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};

/// How a limit is written, for diagnostics.
pub const FORMS: &str = "limit = \"<calls>/<second|minute|hour|day> per actor|address|key|input.<field>\", for example limit = \"10/minute per actor\" or limit = \"5/minute per input.email\"";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Per {
    /// The signed-in caller, by id.
    Actor,
    /// The address the request comes from (the forwarded one behind a proxy nearby).
    Address,
    /// The API key hash, for a key the app knows; otherwise the signed-in caller, and for
    /// nobody (or a key that is nobody's) the address.
    Key,
    /// Normalized lowercase trimmed value of a scalar `[input]` field (e.g. `per input.email`).
    Input(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limit {
    pub max: u32,
    pub window_ms: i64,
    pub per: Per,
}

/// Read a limit as a spec writes it.
pub fn parse(text: &str) -> Result<Limit, String> {
    let (rate, per) = text.split_once(" per ").ok_or("it has no ` per actor`, ` per address`, ` per key` or ` per input.<field>`")?;
    let per = match per.trim() {
        "actor" => Per::Actor,
        "address" | "ip" => Per::Address,
        "key" => Per::Key,
        other => match other.strip_prefix("input.") {
            Some(field) if !field.is_empty() && field.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') => {
                Per::Input(field.to_string())
            }
            _ => return Err(format!("`{other}` is not something to count by")),
        },
    };
    let (max, unit) = rate.trim().split_once('/').ok_or("it has no `/` between the number of calls and the time")?;
    let max: u32 = max.trim().parse().ok().filter(|n| (1..=1_000_000).contains(n)).ok_or("the number of calls is a whole number from 1 to 1,000,000")?;
    let window_ms = match unit.trim() {
        "second" => 1_000,
        "minute" => 60_000,
        "hour" => 3_600_000,
        "day" => 86_400_000,
        other => return Err(format!("`{other}` is not a time this knows")),
    };
    Ok(Limit { max, window_ms, per })
}

/// Who a call is counted for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Who {
    Actor(i64),
    Addr(IpAddr),
    /// The API key's SHA-256 hash.
    Key(String),
    /// Normalized lowercase trimmed value of an input field (`per input.<field>`).
    Input(String),
    /// Not signed in, and the socket would not say where from: all such callers share a count.
    Unknown,
    /// Streams of a live page, which are counted apart from the calls for it (`server::Counted`).
    Stream(Box<Who>),
}

impl Who {
    pub fn as_db_key(&self) -> String {
        match self {
            Who::Actor(id) => format!("a:{id}"),
            Who::Addr(ip) => format!("ip:{ip}"),
            Who::Key(h) => format!("k:{h}"),
            Who::Input(v) => format!("i:{v}"),
            Who::Unknown => "u".to_string(),
            Who::Stream(who) => format!("s:{}", who.as_db_key()),
        }
    }
}

/// An IPv4 or IPv6 CIDR block for trusted crawler / proxy / office allow-lists (`KUMI_RATELIMIT_ALLOW_IPS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cidr {
    V4 { net: u32, mask: u32 },
    V6 { net: u128, mask: u128 },
}

impl Cidr {
    pub fn parse(raw: &str) -> Result<Cidr, String> {
        let s = raw.trim();
        let (addr_str, prefix_str) = match s.split_once('/') {
            Some((a, p)) => (a.trim(), Some(p.trim())),
            None => (s, None),
        };
        let ip: IpAddr = addr_str.parse().map_err(|_| format!("`{s}` is not a valid IP address or CIDR"))?;
        match ip {
            IpAddr::V4(v4) => {
                let bits: u32 = match prefix_str {
                    None => 32,
                    Some(p) => p.parse().ok().filter(|&n| n <= 32).ok_or_else(|| format!("`{s}`: IPv4 prefix length must be 0..=32"))?,
                };
                let mask = if bits == 0 { 0u32 } else { !0u32 << (32 - bits) };
                Ok(Cidr::V4 { net: u32::from(v4) & mask, mask })
            }
            IpAddr::V6(v6) => {
                let bits: u32 = match prefix_str {
                    None => 128,
                    Some(p) => p.parse().ok().filter(|&n| n <= 128).ok_or_else(|| format!("`{s}`: IPv6 prefix length must be 0..=128"))?,
                };
                let mask = if bits == 0 { 0u128 } else { !0u128 << (128 - bits) };
                Ok(Cidr::V6 { net: u128::from(v6) & mask, mask })
            }
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (*self, ip) {
            (Cidr::V4 { net, mask }, IpAddr::V4(v4)) => (u32::from(v4) & mask) == net,
            (Cidr::V4 { net, mask }, IpAddr::V6(v6)) => v6.to_ipv4_mapped().is_some_and(|v4| (u32::from(v4) & mask) == net),
            (Cidr::V6 { net, mask }, IpAddr::V6(v6)) => (u128::from(v6) & mask) == net,
            (Cidr::V6 { net, mask }, IpAddr::V4(v4)) => (u128::from(v4.to_ipv6_mapped()) & mask) == net,
        }
    }
}

/// Parse a comma-separated list of IP addresses or CIDRs (`KUMI_RATELIMIT_ALLOW_IPS`).
pub fn parse_cidr_list(raw: &str) -> Result<Vec<Cidr>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let s = part.trim();
        if s.is_empty() {
            continue;
        }
        out.push(Cidr::parse(s)?);
    }
    Ok(out)
}

/// A trusted reverse-proxy / verified-bot bypass header (`KUMI_RATELIMIT_ALLOW_HEADER=Name: value`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowHeader {
    pub name: String,
    pub value: String,
}

impl AllowHeader {
    pub fn parse(raw: &str) -> Result<AllowHeader, String> {
        let Some((name, value)) = raw.split_once(':') else {
            return Err("KUMI_RATELIMIT_ALLOW_HEADER must be `Header-Name: expected-value` (for example `cf-verified-bot: true`)".into());
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        if name.is_empty() || value.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err("KUMI_RATELIMIT_ALLOW_HEADER must have a valid header name and non-empty expected value".into());
        }
        Ok(AllowHeader { name, value })
    }

    pub fn matches(&self, req: &crate::http::Req) -> bool {
        let Some(got) = req.header(&self.name) else { return false };
        let a = got.trim().as_bytes();
        let b = self.value.as_bytes();
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (&x, &y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Store {
    Memory,
    Db,
}

/// The counts of one process: per script and caller, the end of the window and the calls in it.
#[derive(Default)]
// One map, read in one place: a name for its value would say less than the comment above.
#[allow(clippy::type_complexity)]
pub struct Counters(Mutex<HashMap<(&'static str, Who), (i64, u32)>>);

/// Above this many counts, the ones whose window is over are dropped.
const SWEEP_AT: usize = 100_000;

impl Counters {
    /// Count one call at `now_ms` (the call's own clock). `Err` holds the seconds until the
    /// window ends, for `Retry-After`: the call is over the limit and is not counted.
    pub fn hit(&self, script: &'static str, limit: &Limit, who: Who, now_ms: i64) -> Result<(), i64> {
        let until = (now_ms.div_euclid(limit.window_ms) + 1) * limit.window_ms;
        let mut counts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let key = (script, who);
        if !counts.contains_key(&key) && counts.len() >= SWEEP_AT {
            counts.retain(|_, (end, _)| *end > now_ms);
            if counts.len() >= SWEEP_AT {
                // High-cardinality flood inside a live window (e.g. unique `per input.*` values):
                // drop single-hit spray entries first so high-count callers stay throttled, then
                // trim down to half capacity so memory stays bounded and sweeps stay amortized O(1).
                counts.retain(|_, (_, n)| *n > 1);
                if counts.len() > SWEEP_AT * 3 / 4 {
                    let drop_target = counts.len().saturating_sub(SWEEP_AT / 2);
                    let mut dropped = 0usize;
                    counts.retain(|_, _| {
                        if dropped < drop_target {
                            dropped += 1;
                            false
                        } else {
                            true
                        }
                    });
                }
            }
        }
        let entry = counts.entry(key).or_insert((until, 0));
        if entry.0 != until {
            *entry = (until, 0);
        }
        if entry.1 >= limit.max {
            return Err(((until - now_ms) as f64 / 1000.0).ceil().max(1.0) as i64);
        }
        entry.1 += 1;
        Ok(())
    }
}

/// The limits of the app this process serves, by script, and whether any counts by address.
static LIMITS: OnceLock<(HashMap<&'static str, Limit>, bool)> = OnceLock::new();
/// Optional per-script roles exempt from rate limiting (`limit_unless_role`).
static EXEMPT: OnceLock<HashMap<&'static str, &'static [&'static str]>> = OnceLock::new();
/// Optional per-script shared bucket key (`limit_bucket = "api"`).
static BUCKETS: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
static COUNTS: OnceLock<Counters> = OnceLock::new();
/// Rate-limit backing store (`memory` by default, or `db` via `KUMI_RATELIMIT_STORE=db`).
static STORE: OnceLock<Store> = OnceLock::new();
/// Optional CIDR allow-list (`KUMI_RATELIMIT_ALLOW_IPS`) exempting verified crawlers / internal IPs.
static ALLOW_IPS: OnceLock<Vec<Cidr>> = OnceLock::new();
/// Optional trusted proxy/edge bypass header (`KUMI_RATELIMIT_ALLOW_HEADER`).
static ALLOW_HEADER: OnceLock<Option<AllowHeader>> = OnceLock::new();

/// Called by a generated `main` before the server starts, with every `(script, limit)` the
/// app declares. `KUMI_RATE_LIMITS=off` switches all of them off (for a load test).
pub fn declare(declared: &[(&'static str, &'static str)]) -> Result<(), String> {
    match std::env::var("KUMI_RATE_LIMITS").as_deref() {
        Err(_) | Ok("on") => {}
        Ok("off") => return Ok(()),
        Ok(other) => return Err(format!("KUMI_RATE_LIMITS={other} is not a setting this server knows. Use `on` (the default) or `off`.")),
    }
    let store = match std::env::var("KUMI_RATELIMIT_STORE").as_deref() {
        Err(_) | Ok("") | Ok("memory") => Store::Memory,
        Ok("db") => Store::Db,
        Ok(other) => return Err(format!("KUMI_RATELIMIT_STORE={other} is not a setting this server knows. Use `memory` (the default) or `db`.")),
    };
    let allow_ips = match std::env::var("KUMI_RATELIMIT_ALLOW_IPS") {
        Ok(raw) if !raw.trim().is_empty() => parse_cidr_list(&raw).map_err(|why| format!("KUMI_RATELIMIT_ALLOW_IPS: {why}"))?,
        _ => Vec::new(),
    };
    let allow_header = match std::env::var("KUMI_RATELIMIT_ALLOW_HEADER") {
        Ok(raw) if !raw.trim().is_empty() => Some(AllowHeader::parse(&raw)?),
        _ => None,
    };
    let mut limits = HashMap::new();
    for (script, text) in declared {
        limits.insert(*script, parse(text).map_err(|why| format!("script {script}: cannot read limit `{text}`: {why}"))?);
    }
    let by_address = !allow_ips.is_empty() || limits.values().any(|l| matches!(l.per, Per::Address | Per::Key));
    let _ = STORE.set(store);
    let _ = ALLOW_IPS.set(allow_ips);
    let _ = ALLOW_HEADER.set(allow_header);
    let _ = LIMITS.set((limits, by_address));
    Ok(())
}

/// Declare roles exempt from a script's rate limit (`limit_unless_role`).
pub fn declare_exempt(exempt: &[(&'static str, &'static [&'static str])]) {
    let mut map = HashMap::new();
    for &(script, roles) in exempt {
        if !roles.is_empty() {
            map.insert(script, roles);
        }
    }
    let _ = EXEMPT.set(map);
}

/// True when `role` is exempt from `script`'s rate limit.
pub fn is_exempt(script: &str, role: &str) -> bool {
    EXEMPT.get().and_then(|m| m.get(script)).is_some_and(|roles| roles.contains(&role))
}

/// Declare shared bucket keys (`(script, bucket_key)`) for scripts using `limit_bucket`.
pub fn declare_buckets(buckets: &[(&'static str, &'static str)]) {
    let mut map = HashMap::new();
    for &(script, bucket) in buckets {
        map.insert(script, bucket);
    }
    let _ = BUCKETS.set(map);
}

/// The limit of a script, when it has one. One load of a pointer for an app without limits.
pub fn of(script: &str) -> Option<(&'static str, &'static Limit)> {
    LIMITS.get()?.0.get_key_value(script).map(|(k, v)| (*k, v))
}

/// True when some script counts by address: the connection layer then keeps each
/// connection's address.
pub fn by_address() -> bool {
    LIMITS.get().is_some_and(|l| l.1)
}

/// True when this request is exempt from rate limits via `KUMI_RATELIMIT_ALLOW_HEADER` or `KUMI_RATELIMIT_ALLOW_IPS`.
pub fn is_request_allowed(req: &crate::http::Req, peer: Option<IpAddr>) -> bool {
    if let Some(Some(hdr)) = ALLOW_HEADER.get()
        && hdr.matches(req)
    {
        return true;
    }
    if let Some(cidrs) = ALLOW_IPS.get()
        && !cidrs.is_empty()
        && let Some(peer) = peer
    {
        let client_ip = crate::net::request_addr(peer, req);
        if cidrs.iter().any(|c| c.contains(client_ip)) {
            return true;
        }
    }
    false
}

/// True when `KUMI_RATELIMIT_STORE=db` is active (shared database counters across replicas).
pub fn use_db_store() -> bool {
    STORE.get().copied() == Some(Store::Db)
}

/// Effective bucket key for `script` (`limit_bucket` if declared, else `script`).
pub fn bucket_of(script: &'static str) -> &'static str {
    BUCKETS.get().and_then(|m| m.get(script).copied()).unwrap_or(script)
}

/// Count one call against this process's in-memory counters.
pub fn check(script: &'static str, limit: &Limit, who: Who, now_ms: i64) -> Result<(), i64> {
    let bucket = bucket_of(script);
    COUNTS.get_or_init(Counters::default).hit(bucket, limit, who, now_ms)
}

/// Count one call atomically in `kumi_ratelimits` (shared across all server replicas with zero Redis).
/// Works identically on both SQLite and PostgreSQL via single-statement `ON CONFLICT DO UPDATE ... RETURNING`.
pub fn check_db(conn: &mut dyn Conn, script: &'static str, limit: &Limit, who: &Who, now_ms: i64) -> Result<Result<(), i64>, DbError> {
    let bucket = bucket_of(script);
    let until = (now_ms.div_euclid(limit.window_ms) + 1) * limit.window_ms;
    let max_i64 = limit.max as i64;
    let rows = conn.query(
        "INSERT INTO kumi_ratelimits (bucket, who, window_end_ms, hits) \
         VALUES (?1, ?2, ?3, 1) \
         ON CONFLICT (bucket, who) DO UPDATE SET \
           hits = CASE \
             WHEN kumi_ratelimits.window_end_ms != excluded.window_end_ms THEN 1 \
             WHEN kumi_ratelimits.hits <= ?4 THEN kumi_ratelimits.hits + 1 \
             ELSE kumi_ratelimits.hits \
           END, \
           window_end_ms = excluded.window_end_ms \
         RETURNING hits",
        &[Val::Text(bucket.to_string()), Val::Text(who.as_db_key()), Val::Int(until), Val::Int(max_i64)],
    )?;
    let hits = match rows.first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        _ => 1,
    };
    if hits > max_i64 { Ok(Err(((until - now_ms) as f64 / 1000.0).ceil().max(1.0) as i64)) } else { Ok(Ok(())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_are_counted_apart_from_calls_and_up_to_the_same_limit() {
        let limit = parse("2/minute per actor").unwrap();
        let (call, stream) = (|| Who::Actor(7), || Who::Stream(Box::new(Who::Actor(7))));
        let ask = |who| check("limits/apart", &limit, who, 1_000).is_ok();
        assert_eq!([ask(call()), ask(stream()), ask(call()), ask(stream()), ask(call()), ask(stream())], [true, true, true, true, false, false]);
    }

    #[test]
    fn limits_are_read_as_written_and_mistakes_say_what_is_wrong() {
        assert_eq!(parse("10/minute per actor"), Ok(Limit { max: 10, window_ms: 60_000, per: Per::Actor }));
        assert_eq!(parse("1/second per address"), Ok(Limit { max: 1, window_ms: 1_000, per: Per::Address }));
        assert_eq!(parse(" 500 / day per address "), Ok(Limit { max: 500, window_ms: 86_400_000, per: Per::Address }));
        assert_eq!(parse("3/hour per actor").unwrap().window_ms, 3_600_000);
        assert_eq!(parse("20/minute per key"), Ok(Limit { max: 20, window_ms: 60_000, per: Per::Key }));
        assert_eq!(parse("5/minute per input.email"), Ok(Limit { max: 5, window_ms: 60_000, per: Per::Input("email".to_string()) }));
        for (text, why) in [
            ("10/minute", "no ` per actor`"),
            ("10 per actor", "no `/`"),
            ("10/week per actor", "`week` is not a time"),
            ("0/minute per actor", "from 1 to"),
            ("ten/minute per actor", "from 1 to"),
            ("10/minute per user", "`user` is not something to count by"),
        ] {
            assert!(parse(text).unwrap_err().contains(why), "{text}: {:?}", parse(text));
        }
    }

    #[test]
    fn a_window_holds_so_many_calls_per_caller_and_starts_over_by_the_calls_clock() {
        let c = Counters::default();
        let limit = parse("3/minute per actor").unwrap();
        // A window is a minute of the clock the calls carry: 12:00:00 to 12:01:00.
        // Written out, so that the test says how the window is found.
        #[allow(clippy::identity_op)]
        let noon = 1_800_000_000_000i64;
        for ms in [0, 10, 59_000] {
            assert_eq!(c.hit("notes/add", &limit, Who::Actor(7), noon + ms), Ok(()));
        }
        // The fourth is over, and is told how long until the window ends.
        assert_eq!(c.hit("notes/add", &limit, Who::Actor(7), noon + 59_000), Err(1));
        assert_eq!(c.hit("notes/add", &limit, Who::Actor(7), noon + 30_500), Err(30));
        // Another caller, and the same caller on another script, have counts of their own.
        assert_eq!(c.hit("notes/add", &limit, Who::Actor(8), noon + 59_000), Ok(()));
        assert_eq!(c.hit("notes/list", &limit, Who::Actor(7), noon + 59_000), Ok(()));
        let addr = Who::Addr("203.0.113.9".parse().unwrap());
        assert_eq!(c.hit("notes/add", &limit, addr.clone(), noon + 59_000), Ok(()));
        // The next minute starts over; a refused call did not count towards it.
        for _ in 0..3 {
            assert_eq!(c.hit("notes/add", &limit, Who::Actor(7), noon + 60_000), Ok(()));
        }
        assert_eq!(c.hit("notes/add", &limit, Who::Actor(7), noon + 60_001), Err(60));
    }

    #[test]
    fn counts_whose_window_is_over_are_dropped_when_there_are_many() {
        let c = Counters::default();
        let limit = parse("1/second per address").unwrap();
        for i in 0..SWEEP_AT as i64 {
            let _ = c.hit("a/b", &limit, Who::Actor(i), 5_000);
        }
        assert_eq!(c.0.lock().unwrap().len(), SWEEP_AT);
        let _ = c.hit("a/b", &limit, Who::Actor(-1), 9_000);
        assert_eq!(c.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn high_cardinality_live_window_flood_stays_bounded_and_preserves_throttled_callers() {
        let c = Counters::default();
        let limit = parse("2/hour per input.email").unwrap();
        let now = 3_600_000;
        // One caller hits the limit twice (now throttled).
        assert_eq!(c.hit("auth/login", &limit, Who::Input("victim@example.com".into()), now), Ok(()));
        assert_eq!(c.hit("auth/login", &limit, Who::Input("victim@example.com".into()), now), Ok(()));
        assert!(c.hit("auth/login", &limit, Who::Input("victim@example.com".into()), now).is_err());
        // Flood SWEEP_AT + 5_000 unique single-hit keys within the same live window.
        for i in 0..(SWEEP_AT + 5_000) {
            let _ = c.hit("auth/login", &limit, Who::Input(format!("spray-{i}@example.com")), now);
        }
        let len = c.0.lock().unwrap().len();
        assert!(len <= SWEEP_AT, "counter map grew past cap: {len}");
        // The high-count throttled caller was preserved when 1-hit spray entries were pruned.
        assert!(c.hit("auth/login", &limit, Who::Input("victim@example.com".into()), now).is_err());
    }

    #[test]
    fn cidr_and_header_allow_lists_match_and_reject_bad_config() {
        let cidrs = parse_cidr_list("66.249.64.0/19, 10.0.0.5, 2001:4860:4801::/48, ::1").unwrap();
        assert!(cidrs.iter().any(|c| c.contains("66.249.66.1".parse().unwrap())));
        assert!(!cidrs.iter().any(|c| c.contains("66.249.96.1".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("10.0.0.5".parse().unwrap())));
        assert!(!cidrs.iter().any(|c| c.contains("10.0.0.6".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("2001:4860:4801:2001::1".parse().unwrap())));
        assert!(cidrs.iter().any(|c| c.contains("::1".parse().unwrap())));
        assert!(parse_cidr_list("10.0.0.0/33").is_err());
        assert!(parse_cidr_list("not-an-ip").is_err());

        let hdr = AllowHeader::parse("CF-Verified-Bot: true").unwrap();
        assert_eq!(hdr.name, "cf-verified-bot");
        assert_eq!(hdr.value, "true");
        assert!(AllowHeader::parse("missing-colon").is_err());
        assert!(AllowHeader::parse("bad name: val").is_err());
    }

    #[test]
    fn db_backed_ratelimit_counts_enforces_and_rolls_windows_on_sqlite() {
        let mut conn = crate::sqlite::Sqlite::memory();
        crate::sysschema::install(&mut conn, crate::db::Dialect::Sqlite).unwrap();
        let limit = parse("3/minute per actor").unwrap();
        let who = Who::Actor(7);
        let noon = 1_800_000_000_000i64;
        assert_eq!(check_db(&mut conn, "api/search", &limit, &who, noon + 100).unwrap(), Ok(()));
        assert_eq!(check_db(&mut conn, "api/search", &limit, &who, noon + 200).unwrap(), Ok(()));
        assert_eq!(check_db(&mut conn, "api/search", &limit, &who, noon + 300).unwrap(), Ok(()));
        // 4th and 5th calls in the same window are refused without overflowing hits.
        let wait = check_db(&mut conn, "api/search", &limit, &who, noon + 59_000).unwrap().unwrap_err();
        assert_eq!(wait, 1);
        assert!(check_db(&mut conn, "api/search", &limit, &who, noon + 59_500).unwrap().is_err());
        // Different caller has an independent counter.
        assert_eq!(check_db(&mut conn, "api/search", &limit, &Who::Actor(8), noon + 59_500).unwrap(), Ok(()));
        // Next window resets cleanly to 1.
        assert_eq!(check_db(&mut conn, "api/search", &limit, &who, noon + 60_000).unwrap(), Ok(()));
    }
}
