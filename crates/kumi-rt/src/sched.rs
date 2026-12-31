//! Scheduled jobs. A job script may carry `schedule = "..."` in its spec; this file reads that
//! text, works out when it is next due, and keeps each schedule's state in `kumi_schedules`
//! so a restart neither loses a run nor repeats one.
//!
//! All times are UTC. Nothing here reads the clock: the caller passes the time in.
use crate::db::{Conn, DbError, Val};
use crate::server::JobDef;

/// The accepted forms, for diagnostics.
pub const FORMS: &str = "`every <n>s`, `every <n>m`, `every <n>h` or `every <n>d`; `daily HH:MM [TZ]`; or five cron fields `minute hour day-of-month month day-of-week [TZ]` (default UTC, optional IANA zone like `Europe/Copenhagen`)";

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
/// The longest `every` period.
const MAX_EVERY: i64 = 366 * DAY;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    /// A fixed period in milliseconds, counted from 1970-01-01 00:00 UTC: `every 15m` is due at
    /// :00, :15, :30 and :45 whenever the server was started.
    Every(i64),
    Cron(Cron),
}

/// Five cron fields as sets of allowed values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    /// Bit `n` set: minute `n` is allowed.
    minutes: u64,
    hours: u64,
    /// Bits 1 to 31.
    days: u64,
    /// Bits 1 to 12.
    months: u64,
    /// Bits 0 (Sunday) to 6.
    weekdays: u64,
    /// The day-of-month field started with `*`.
    any_day: bool,
    /// The day-of-week field started with `*`.
    any_weekday: bool,
    /// Optional IANA time zone (e.g. `"Europe/Copenhagen"`). `None` = UTC.
    tz: Option<String>,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// One cron field as a bit set. `names` are accepted for values starting at `lo`.
fn field(text: &str, what: &str, lo: u32, hi: u32, names: &[&str]) -> Result<u64, String> {
    let value = |s: &str| -> Result<u32, String> {
        if let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(s)) {
            return Ok(lo + i as u32);
        }
        match s.parse::<u32>() {
            Ok(n) if s.bytes().all(|b| b.is_ascii_digit()) && (lo..=hi).contains(&n) => Ok(n),
            Ok(_) if s.bytes().all(|b| b.is_ascii_digit()) => Err(format!("{what} `{s}` is outside {lo} to {hi}")),
            _ => Err(format!("cannot read {what} `{s}`")),
        }
    };
    let mut set = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            None => (item, 1),
            Some((r, s)) => match s.parse::<u32>() {
                Ok(n) if n >= 1 && s.bytes().all(|b| b.is_ascii_digit()) => (r, n),
                _ => return Err(format!("{what} `{item}`: the step after `/` must be a number from 1 up")),
            },
        };
        let (from, to) = match (range, range.split_once('-')) {
            ("*", _) => (lo, hi),
            (_, Some((a, b))) => (value(a)?, value(b)?),
            // `5/15` means from 5 to the end in steps of 15.
            (one, None) if item.contains('/') => (value(one)?, hi),
            (one, None) => {
                let v = value(one)?;
                (v, v)
            }
        };
        if from > to {
            return Err(format!("{what} `{item}`: the range runs backwards"));
        }
        let mut v = from;
        while v <= to {
            set |= 1 << v;
            v = v.saturating_add(step);
        }
    }
    Ok(set)
}

fn days_in(month: u32) -> u32 {
    match month {
        2 => 29,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Cron {
    fn parse(fields: &[&str], tz: Option<String>) -> Result<Cron, String> {
        let [minute, hour, day, month, weekday] = fields else {
            return Err(format!("a cron schedule has five fields, this has {}", fields.len()));
        };
        let mut weekdays = field(weekday, "day of week", 0, 7, &WEEKDAYS)?;
        // 7 is Sunday too.
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays | 1) & 0x7f;
        }
        let c = Cron {
            minutes: field(minute, "minute", 0, 59, &[])?,
            hours: field(hour, "hour", 0, 23, &[])?,
            days: field(day, "day of month", 1, 31, &[])?,
            months: field(month, "month", 1, 12, &MONTHS)?,
            weekdays,
            any_day: day.starts_with('*'),
            any_weekday: weekday.starts_with('*'),
            tz,
        };
        // `0 0 31 2 *` would never be due. With a day of week as well, cron runs on either.
        let some_date = (1..=12u32).any(|m| c.months & (1 << m) != 0 && (1..=days_in(m)).any(|d| c.days & (1 << d) != 0));
        if !some_date && (c.any_day || c.any_weekday) {
            return Err("no month in this schedule has that day, so it would never run".to_string());
        }
        Ok(c)
    }

    /// Cron's rule: when both day fields are restricted, either may match.
    fn day_matches(&self, day: u32, weekday: u32) -> bool {
        let (d, w) = (self.days & (1 << day) != 0, self.weekdays & (1 << weekday) != 0);
        if self.any_day || self.any_weekday { d && w } else { d || w }
    }

    fn next_after(&self, after_ms: i64) -> i64 {
        if let Some(tz) = &self.tz {
            return self.next_after_tz(after_ms, tz);
        }
        let first = after_ms.div_euclid(MINUTE) + 1;
        let (mut day, mut from) = (first.div_euclid(1440), first.rem_euclid(1440) as u32);
        // A leap day can be eight years away (2096 to 2104).
        for _ in 0..366 * 8 + 2 {
            let (_, month, dom) = civil(day);
            if self.months & (1 << month) != 0 && self.day_matches(dom, (day + 4).rem_euclid(7) as u32) {
                for hour in from / 60..24 {
                    if self.hours & (1 << hour) == 0 {
                        continue;
                    }
                    let start = if hour == from / 60 { from % 60 } else { 0 };
                    let left = self.minutes >> start;
                    if left != 0 {
                        return (day * 1440 + (hour * 60 + start + left.trailing_zeros()) as i64) * MINUTE;
                    }
                }
            }
            day += 1;
            from = 0;
        }
        // Not reached for a schedule `parse` accepted.
        after_ms + 366 * 8 * DAY
    }

    fn next_after_tz(&self, after_ms: i64, tz: &str) -> i64 {
        let off_mins = crate::time::tz_offset_mins(tz, after_ms).unwrap_or(0);
        // Start slightly behind local wall-clock to never miss a match across a fall-back DST hour.
        let local_min = (after_ms + off_mins * MINUTE).div_euclid(MINUTE) - 120;
        let mut day = local_min.div_euclid(1440);
        let mut from = local_min.rem_euclid(1440) as u32;
        for _ in 0..366 * 8 + 3 {
            let (year, month, dom) = civil(day);
            if self.months & (1 << month) != 0 && self.day_matches(dom, (day + 4).rem_euclid(7) as u32) {
                for hour in from / 60..24 {
                    if self.hours & (1 << hour) == 0 {
                        continue;
                    }
                    let start = if hour == from / 60 { from % 60 } else { 0 };
                    let mut m = start;
                    while m < 60 {
                        let left = self.minutes >> m;
                        if left == 0 {
                            break;
                        }
                        m += left.trailing_zeros();
                        if let Some(dt) = crate::time::DateTime::from_tz_local(year, month as i64, dom as i64, hour as i64, m as i64, 0, tz)
                            && dt.ms() > after_ms
                        {
                            return dt.ms();
                        }
                        m += 1;
                    }
                }
            }
            day += 1;
            from = 0;
        }
        after_ms + 366 * 8 * DAY
    }
}

/// Days since 1970-01-01 as (year, month 1-12, day 1-31).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

fn check_tz(tz: &str) -> Result<Option<String>, String> {
    if tz.eq_ignore_ascii_case("UTC") || tz.eq_ignore_ascii_case("Etc/UTC") {
        return Ok(None);
    }
    if crate::time::tz_offset_mins(tz, 0).is_some() {
        Ok(Some(tz.to_string()))
    } else {
        Err(format!("unknown time zone `{tz}` (use an IANA name like `Europe/Copenhagen`, `America/New_York`, or `UTC`)"))
    }
}

fn parse_daily(time: &str, tz: Option<String>) -> Result<Schedule, String> {
    let two = |s: &str, max: u32| s.parse::<u32>().ok().filter(|n| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) && *n <= max);
    match time.split_once(':').and_then(|(h, m)| Some((two(h, 23)?, two(m, 59)?))) {
        Some((h, m)) => Ok(Schedule::Cron(Cron {
            minutes: 1 << m,
            hours: 1 << h,
            days: !1 & 0xffff_ffff,
            months: 0x1ffe,
            weekdays: 0x7f,
            any_day: true,
            any_weekday: true,
            tz,
        })),
        None => Err(format!("`{time}` is not a time of day; write HH:MM from 00:00 to 23:59 (for example `daily 08:30`)")),
    }
}

impl Schedule {
    /// Read a schedule. The error says what is wrong; `FORMS` lists what is accepted.
    pub fn parse(text: &str) -> Result<Schedule, String> {
        let words: Vec<&str> = text.split_ascii_whitespace().collect();
        match words.as_slice() {
            [] => Err("the schedule is empty".to_string()),
            ["every", period] => {
                let unit = match period.bytes().last() {
                    Some(b's') => 1000,
                    Some(b'm') => MINUTE,
                    Some(b'h') => 60 * MINUTE,
                    Some(b'd') => DAY,
                    _ => return Err(format!("`{period}` needs a unit: s, m, h or d (for example `every 15m`)")),
                };
                let digits = &period[..period.len() - 1];
                let n = match digits.parse::<i64>() {
                    Ok(n) if digits.bytes().all(|b| b.is_ascii_digit()) => n,
                    _ => return Err(format!("`{period}` must be a whole number and a unit (for example `every 15m`)")),
                };
                match n.checked_mul(unit) {
                    Some(ms) if n >= 1 && ms <= MAX_EVERY => Ok(Schedule::Every(ms)),
                    Some(_) if n < 1 => Err("the period must be at least 1".to_string()),
                    _ => Err("the period must be at most 366 days".to_string()),
                }
            }
            ["daily", time] => parse_daily(time, None),
            ["daily", time, tz] => {
                let tz = check_tz(tz)?;
                parse_daily(time, tz)
            }
            ["every", ..] => Err("`every` takes one period (for example `every 15m`)".to_string()),
            ["daily", ..] => {
                Err("`daily` takes one time and an optional IANA time zone (for example `daily 08:30` or `daily 08:30 Europe/Copenhagen`)".to_string())
            }
            fields if fields.len() == 5 => Cron::parse(fields, None).map(Schedule::Cron),
            fields if fields.len() == 6 && (fields[5].contains('/') || fields[5].eq_ignore_ascii_case("UTC")) => {
                let tz = check_tz(fields[5])?;
                Cron::parse(&fields[..5], tz).map(Schedule::Cron)
            }
            _ => Err("this is not a schedule".to_string()),
        }
    }

    /// The first time this schedule is due strictly after `after_ms`.
    pub fn next_after(&self, after_ms: i64) -> i64 {
        match self {
            Schedule::Every(period) => (after_ms.div_euclid(*period) + 1) * period,
            Schedule::Cron(c) => c.next_after(after_ms),
        }
    }
}

/// The scheduled jobs of an app, read from `JobDef::schedule`.
pub type Schedules = Vec<(&'static str, Schedule)>;

/// Bring `kumi_schedules` in line with the app, at start: a new schedule gets its first due
/// time (the next one after `now_ms`, never "now"), a changed one is planned again, one that is
/// gone is removed, and an unchanged one is left alone so a restart does not move it.
///
/// A schedule that is due later than the second of its times after `now_ms` was planned by a
/// clock that ran far ahead; it is brought back to the first, so a clock that jumped forward
/// and was corrected does not leave the job waiting for a time far in the future. (One due
/// time of slack, because another server process whose clock is a moment ahead may rightly
/// have moved the schedule on already.)
///
/// Two server processes may do this at the same moment. The one the database stops, or whose
/// insert finds the row already there, looks again: what it finds is then what it wanted.
static SCHEDULES_DEFAULT_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Configure the app-level default when `KUMI_SCHEDULES` is unset (`[jobs] schedules_default = "off"`).
pub fn set_default_off(off: bool) {
    SCHEDULES_DEFAULT_OFF.store(off, std::sync::atomic::Ordering::Relaxed);
}

/// Check `KUMI_SCHEDULES` at server startup so a typo fails loudly before binding the port.
pub fn check_settings(jobs: &[JobDef]) -> Result<(), String> {
    parse_schedule_filter(crate::run::env_kumi("KUMI_SCHEDULES").as_deref(), jobs).map(|_| ())
}

/// Parse `KUMI_SCHEDULES`:
/// - unset or empty -> `Ok(Some(Vec::new()))` if `[jobs] schedules_default = "off"`, else `Ok(None)` (all active)
/// - `"all"` -> `Ok(None)` (all declared schedules active)
/// - `"off"` or `"none"` -> `Ok(Some(Vec::new()))` (no schedules active)
/// - comma-separated declared scheduled script IDs -> `Ok(Some(list))`
fn parse_schedule_filter(raw: Option<&str>, jobs: &[JobDef]) -> Result<Option<Vec<String>>, String> {
    parse_schedule_filter_with_default(raw, jobs, SCHEDULES_DEFAULT_OFF.load(std::sync::atomic::Ordering::Relaxed))
}

fn parse_schedule_filter_with_default(raw: Option<&str>, jobs: &[JobDef], default_off: bool) -> Result<Option<Vec<String>>, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return if default_off { Ok(Some(Vec::new())) } else { Ok(None) };
    };
    if raw.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    if raw.eq_ignore_ascii_case("off") || raw.eq_ignore_ascii_case("none") {
        return Ok(Some(Vec::new()));
    }
    let declared: Vec<&str> = jobs.iter().filter(|j| j.schedule.is_some()).map(|j| j.script).collect();
    let mut selected = Vec::new();
    for part in raw.split(',') {
        let name = part.trim();
        if name.is_empty() {
            continue;
        }
        if !declared.contains(&name) {
            let known = if declared.is_empty() { "none".to_string() } else { declared.join(", ") };
            return Err(format!(
                "KUMI_SCHEDULES names `{name}`, which is not a scheduled job in this app (declared scheduled jobs: {known}; use `all`, `off`, or a comma-separated list)"
            ));
        }
        if !selected.iter().any(|s: &String| s == name) {
            selected.push(name.to_string());
        }
    }
    if selected.is_empty() {
        return Err("KUMI_SCHEDULES is empty; use `all`, `off`, or a comma-separated list of scheduled job names".to_string());
    }
    Ok(Some(selected))
}

pub fn sync(conn: &mut dyn Conn, jobs: &[JobDef], now_ms: i64) -> Result<Schedules, DbError> {
    sync_filtered_with_default(
        conn,
        jobs,
        now_ms,
        crate::run::env_kumi("KUMI_SCHEDULES").as_deref(),
        SCHEDULES_DEFAULT_OFF.load(std::sync::atomic::Ordering::Relaxed),
    )
}

fn sync_filtered_with_default(conn: &mut dyn Conn, jobs: &[JobDef], now_ms: i64, filter_raw: Option<&str>, default_off: bool) -> Result<Schedules, DbError> {
    let filter = parse_schedule_filter_with_default(filter_raw, jobs, default_off).map_err(DbError)?;
    if matches!(filter.as_deref(), Some([])) {
        return Ok(Schedules::new());
    }
    let mut scheds = Schedules::new();
    for job in jobs {
        let Some(text) = job.schedule else { continue };
        if let Some(allowed) = &filter
            && !allowed.iter().any(|a| a == job.script)
        {
            continue;
        }
        match Schedule::parse(text) {
            Ok(s) => scheds.push((job.script, s)),
            // `kumi check` refuses these, so this is a binary built some other way.
            Err(e) => crate::log::script_error("schedule", job.script, &format!("schedule `{text}` is ignored: {e}")),
        }
    }
    let prune = filter.is_none();
    let mut tries = 0;
    loop {
        match sync_once(conn, jobs, &scheds, now_ms, prune) {
            Err(e) if tries < 5 && (crate::postgres::retryable(&e) || crate::postgres::sqlstate(&e) == Some("23505")) => tries += 1,
            Err(e) => return Err(e),
            Ok(()) => return Ok(scheds),
        }
    }
}

fn sync_once(conn: &mut dyn Conn, jobs: &[JobDef], scheds: &Schedules, now_ms: i64, prune: bool) -> Result<(), DbError> {
    let text_of = |script: &str| jobs.iter().find(|j| j.script == script).and_then(|j| j.schedule).unwrap_or("");
    let have = conn.query("SELECT script, spec, next_ms FROM kumi_schedules", &[])?;
    // What each row should say: `None` for "as it is".
    let wanted = |r: &[Val]| -> Option<Option<i64>> {
        let (Val::Text(script), Val::Text(spec), Val::Int(next)) = (&r[0], &r[1], &r[2]) else { return None };
        let (_, sched) = scheds.iter().find(|(s, _)| s == script)?;
        if text_of(script) != spec {
            return None;
        }
        let planned = sched.next_after(now_ms);
        Some((*next > sched.next_after(planned)).then_some(planned))
    };
    let unchanged = if prune {
        have.len() == scheds.len() && have.iter().all(|r| wanted(r) == Some(None))
    } else {
        scheds.iter().all(|(script, _)| have.iter().find(|r| r[0] == Val::Text((*script).to_string())).is_some_and(|r| wanted(r) == Some(None)))
    };
    if unchanged {
        return Ok(());
    }
    conn.begin(true)?;
    let done = (|| -> Result<(), DbError> {
        if prune {
            for r in &have {
                let Val::Text(script) = &r[0] else { continue };
                if !scheds.iter().any(|(s, _)| s == script) {
                    conn.exec("DELETE FROM kumi_schedules WHERE script = ?1", &[script.into()])?;
                }
            }
        }
        for (script, sched) in scheds {
            let (text, next) = (text_of(script), sched.next_after(now_ms));
            match have.iter().find(|r| r[0] == Val::Text(script.to_string())) {
                None => {
                    conn.exec("INSERT INTO kumi_schedules (script, spec, next_ms) VALUES (?1, ?2, ?3)", &[(*script).into(), text.into(), Val::Int(next)])?
                }
                Some(r) if r[1] != Val::Text(text.to_string()) => {
                    conn.exec("UPDATE kumi_schedules SET spec = ?1, next_ms = ?2 WHERE script = ?3", &[text.into(), Val::Int(next), (*script).into()])?
                }
                // Planned by a clock that ran far ahead: back to the next time by this clock.
                Some(r) if matches!(&r[2], Val::Int(have) if *have > sched.next_after(next)) => conn.exec(
                    "UPDATE kumi_schedules SET next_ms = ?1 WHERE script = ?2 AND next_ms > ?3",
                    &[Val::Int(next), (*script).into(), Val::Int(sched.next_after(next))],
                )?,
                Some(_) => 0,
            };
        }
        conn.commit()
    })();
    if done.is_err() {
        // Also after a commit that failed: the connection must not stay inside a transaction.
        let _ = conn.rollback();
    }
    done
}

/// When the earliest unpaused schedule is due. `None` when there are none.
pub fn next_due(conn: &mut dyn Conn) -> Result<Option<i64>, DbError> {
    let rows = conn.query("SELECT MIN(next_ms) FROM kumi_schedules WHERE paused IS NULL", &[])?;
    Ok(match rows.first().and_then(|r| r.first()) {
        Some(Val::Int(at)) => Some(*at),
        _ => None,
    })
}

/// Queue every schedule that is due at `now_ms`, each in one transaction that adds the job and
/// moves the schedule on. However many due times passed, the job is queued once, and the next
/// due time is the first one after `now_ms`. A schedule whose previous run is still waiting or
/// retrying is moved on without queueing another. `max_attempts` is the worker's retry limit.
///
/// With several server processes on one database, each of them sees the same due time. Only
/// one moves the schedule on. The others find out in one of two ways, depending on the
/// database: their update changes no row (the due time is no longer the one they read), or
/// PostgreSQL stops their transaction because it collided with the winner's
/// (`postgres::retryable`). Either way the job is queued, by someone else, and this process
/// reads the schedule again to learn when it is due next.
///
/// Returns how many jobs were queued and when the earliest schedule is due next.
pub fn queue_due(conn: &mut dyn Conn, scheds: &Schedules, now_ms: i64, max_attempts: i64) -> Result<(usize, Option<i64>), DbError> {
    let rows = conn.query("SELECT script, next_ms, last_job FROM kumi_schedules WHERE paused IS NULL", &[])?;
    let (mut queued, mut earliest) = (0, None::<i64>);
    for r in &rows {
        let (Val::Text(script), Val::Int(due)) = (&r[0], &r[1]) else { continue };
        // A row this binary has no schedule for belongs to another version of the app.
        let Some((_, sched)) = scheds.iter().find(|(s, _)| s == script) else { continue };
        let mut next = *due;
        if *due <= now_ms {
            next = sched.next_after(now_ms);
            let last_job = if let Val::Int(id) = &r[2] { Some(*id) } else { None };
            conn.begin(true)?;
            let moved = advance(conn, script, *due, next, last_job, now_ms, max_attempts).and_then(|n| conn.commit().map(|()| n));
            match moved {
                Ok(n) => queued += n,
                Err(e) => {
                    let _ = conn.rollback();
                    if !crate::postgres::retryable(&e) {
                        return Err(e);
                    }
                    // Another process moved this schedule on at the same moment.
                }
            }
            // Whoever moved it: the row says when it is due next.
            let now_due = conn.query("SELECT next_ms FROM kumi_schedules WHERE script = ?1", &[script.into()])?;
            if let Some(Val::Int(at)) = now_due.first().and_then(|r| r.first()) {
                next = *at;
            }
        }
        earliest = Some(earliest.map_or(next, |e| e.min(next)));
    }
    Ok((queued, earliest))
}

/// Inside a transaction: move one due schedule on and queue its job. Returns how many jobs
/// were queued (0 or 1).
fn advance(conn: &mut dyn Conn, script: &str, due: i64, next: i64, last_job: Option<i64>, now_ms: i64, max_attempts: i64) -> Result<usize, DbError> {
    if let Some(id) = last_job {
        let waiting = conn.query(
            "SELECT 1 FROM kumi_jobs WHERE id = ?1 AND done_ms IS NULL AND attempts < COALESCE(max_attempts, ?2)",
            &[Val::Int(id), Val::Int(max_attempts)],
        )?;
        if !waiting.is_empty() {
            conn.exec("UPDATE kumi_schedules SET next_ms = ?1 WHERE script = ?2 AND next_ms = ?3", &[Val::Int(next), script.into(), Val::Int(due)])?;
            return Ok(0);
        }
    }
    // Only the process that finds the due time unchanged queues the job, so two servers on one
    // database do not both queue it. (On PostgreSQL the loser's update fails instead, with an
    // error `queue_due` reads as "someone else did it".)
    let moved = conn.exec(
        "UPDATE kumi_schedules SET next_ms = ?1, last_ms = ?2 WHERE script = ?3 AND next_ms = ?4",
        &[Val::Int(next), Val::Int(now_ms), script.into(), Val::Int(due)],
    )?;
    if moved != 1 {
        return Ok(0);
    }
    let pol = crate::worker::policy_of(script);
    let max_val = if pol.max_attempts == crate::worker::MAX_ATTEMPTS { Val::Null } else { Val::Int(pol.max_attempts) };
    let cl_val = pol.conc_limit.map_or(Val::Null, Val::Int);
    let job = conn.insert(
        "INSERT INTO kumi_jobs (script, payload, run_at_ms, max_attempts, conc_limit) VALUES (?1, '{}', ?2, ?3, ?4) RETURNING id",
        &[script.into(), Val::Int(now_ms), max_val, cl_val],
    )?;
    conn.exec("UPDATE kumi_schedules SET last_job = ?1 WHERE script = ?2", &[Val::Int(job), script.into()])?;
    // The queue keeps one finished row per schedule, not one per run.
    if let Some(id) = last_job {
        conn.exec("DELETE FROM kumi_jobs WHERE id = ?1 AND done_ms IS NOT NULL", &[Val::Int(id)])?;
    }
    Ok(1)
}

/// One scheduled job, as the dashboard reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleRow {
    pub script: String,
    /// The schedule as the spec writes it.
    pub spec: String,
    pub next_ms: i64,
    /// When the job was last queued. `None` before the first run.
    pub last_ms: Option<i64>,
    pub last: LastRun,
    /// What the last run's most recent failed attempt said.
    pub last_error: Option<String>,
    /// When the schedule was paused, or `None` when active.
    pub paused: Option<i64>,
}

/// What became of a schedule's most recent run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastRun {
    /// It has not been due yet.
    Never,
    /// Queued; not run yet, or waiting to be retried.
    Waiting,
    /// Finished at this time.
    Done(i64),
    /// Gave up after the worker's retry limit.
    Failed,
}

/// Every schedule with its next and last run, ordered by script.
pub fn list(conn: &mut dyn Conn) -> Result<Vec<ScheduleRow>, DbError> {
    let max_attempts = crate::worker::MAX_ATTEMPTS;
    let rows = conn.query(
        "SELECT s.script, s.spec, s.next_ms, s.last_ms, s.last_job, j.done_ms, j.attempts, j.error, s.paused FROM kumi_schedules s LEFT JOIN kumi_jobs j ON j.id = s.last_job ORDER BY s.script",
        &[],
    )?;
    let mut out = Vec::new();
    for r in rows {
        let [Val::Text(script), Val::Text(spec), Val::Int(next_ms), last_ms, last_job, done_ms, attempts, error, paused] = r.as_slice() else {
            return Err(DbError(format!("schedules: unexpected row {r:?}")));
        };
        let last = match (last_job, done_ms, attempts) {
            (Val::Null, _, _) => LastRun::Never,
            (_, Val::Int(done), _) => LastRun::Done(*done),
            (_, _, Val::Int(n)) if *n >= max_attempts => LastRun::Failed,
            (_, _, Val::Int(_)) => LastRun::Waiting,
            // The queue row is gone (cleaned up by hand): the run finished, when is not known.
            _ => LastRun::Done(if let Val::Int(t) = last_ms { *t } else { 0 }),
        };
        out.push(ScheduleRow {
            script: script.clone(),
            spec: spec.clone(),
            next_ms: *next_ms,
            last_ms: if let Val::Int(t) = last_ms { Some(*t) } else { None },
            last,
            last_error: if let Val::Text(e) = error { Some(e.clone()) } else { None },
            paused: if let Val::Int(p) = paused { Some(*p) } else { None },
        });
    }
    Ok(out)
}

/// Pause a schedule at `now_ms`. Returns `true` when the row transitioned from active to paused.
pub fn pause(conn: &mut dyn Conn, script: &str, now_ms: i64) -> Result<bool, DbError> {
    Ok(conn.exec("UPDATE kumi_schedules SET paused = ?1 WHERE script = ?2 AND paused IS NULL", &[Val::Int(now_ms), script.into()])? == 1)
}

/// Resume a paused schedule, moving `next_ms` to the next slot after `now_ms` so a long pause
/// does not immediately fire a stale run. Returns `true` when transitioned from paused to active.
pub fn resume(conn: &mut dyn Conn, script: &str, spec: &str, now_ms: i64) -> Result<bool, DbError> {
    let sched = Schedule::parse(spec).map_err(DbError)?;
    let next = sched.next_after(now_ms);
    Ok(conn.exec("UPDATE kumi_schedules SET paused = NULL, next_ms = ?1 WHERE script = ?2 AND paused IS NOT NULL", &[Val::Int(next), script.into()])? == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Dialect;
    use crate::sqlite::Sqlite;

    /// A UTC time as Unix milliseconds.
    fn at(y: i64, m: u32, d: u32, h: i64, mi: i64) -> i64 {
        // Days from the civil date, the inverse of `civil`.
        let y2 = if m <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2.rem_euclid(400);
        let mp = (m as i64 + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        assert_eq!(civil(days), (y, m, d));
        days * DAY + h * 3_600_000 + mi * MINUTE
    }

    fn next(spec: &str, after: i64) -> i64 {
        Schedule::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}")).next_after(after)
    }

    #[test]
    fn every_counts_from_the_epoch() {
        assert_eq!(Schedule::parse("every 1s"), Ok(Schedule::Every(1000)));
        assert_eq!(Schedule::parse("every 15m"), Ok(Schedule::Every(900_000)));
        assert_eq!(Schedule::parse("  every   2h "), Ok(Schedule::Every(7_200_000)));
        assert_eq!(Schedule::parse("every 366d"), Ok(Schedule::Every(366 * DAY)));
        let t = at(2026, 12, 3, 9, 7) + 12_345;
        assert_eq!(next("every 1s", t), at(2026, 12, 3, 9, 7) + 13_000);
        assert_eq!(next("every 15m", t), at(2026, 12, 3, 9, 15));
        assert_eq!(next("every 2h", t), at(2026, 12, 3, 10, 0));
        assert_eq!(next("every 1d", t), at(2026, 12, 4, 0, 0));
        // Exactly on a due time: the next one, never the same one again.
        assert_eq!(next("every 15m", at(2026, 12, 3, 9, 15)), at(2026, 12, 3, 9, 30));
        assert_eq!(next("every 15m", at(2026, 12, 3, 9, 15) - 1), at(2026, 12, 3, 9, 15));
        // Across midnight and a month end.
        assert_eq!(next("every 7h", at(2026, 11, 30, 23, 30)), at(2026, 12, 1, 6, 0));
    }

    #[test]
    fn daily_runs_once_a_day_at_that_time() {
        assert_eq!(next("daily 08:30", at(2026, 12, 3, 8, 29)), at(2026, 12, 3, 8, 30));
        assert_eq!(next("daily 08:30", at(2026, 12, 3, 8, 30)), at(2026, 12, 4, 8, 30));
        assert_eq!(next("daily 08:30", at(2026, 12, 3, 8, 30) + 59_999), at(2026, 12, 4, 8, 30));
        // Midnight, month end, year end, leap day.
        assert_eq!(next("daily 00:00", at(2026, 12, 3, 23, 59)), at(2026, 12, 4, 0, 0));
        assert_eq!(next("daily 00:00", at(2026, 12, 4, 0, 0)), at(2026, 12, 5, 0, 0));
        assert_eq!(next("daily 23:59", at(2026, 11, 30, 23, 59)), at(2026, 12, 1, 23, 59));
        assert_eq!(next("daily 06:00", at(2026, 12, 31, 7, 0)), at(2027, 1, 1, 6, 0));
        assert_eq!(next("daily 06:00", at(2028, 2, 28, 7, 0)), at(2028, 2, 29, 6, 0));
        assert_eq!(next("daily 06:00", at(2027, 2, 28, 7, 0)), at(2027, 3, 1, 6, 0));
        assert_eq!(Schedule::parse("daily 08:30"), Schedule::parse("30 8 * * *"));
    }

    #[test]
    fn cron_fields_take_lists_ranges_and_steps() {
        // 2026-12-03 is a Thursday.
        let t = at(2026, 12, 3, 9, 7);
        assert_eq!(next("* * * * *", t), at(2026, 12, 3, 9, 8));
        assert_eq!(next("* * * * *", t + 59_999), at(2026, 12, 3, 9, 8));
        assert_eq!(next("*/15 * * * *", t), at(2026, 12, 3, 9, 15));
        assert_eq!(next("0,20,40 * * * *", t), at(2026, 12, 3, 9, 20));
        assert_eq!(next("10-12 * * * *", t), at(2026, 12, 3, 9, 10));
        assert_eq!(next("10-12 * * * *", at(2026, 12, 3, 9, 12)), at(2026, 12, 3, 10, 10));
        assert_eq!(next("50-59/4 * * * *", at(2026, 12, 3, 9, 55)), at(2026, 12, 3, 9, 58));
        assert_eq!(next("5/20 * * * *", at(2026, 12, 3, 9, 26)), at(2026, 12, 3, 9, 45));
        assert_eq!(next("0 9-17/4 * * *", t), at(2026, 12, 3, 13, 0));
        assert_eq!(next("0 9-17/4 * * *", at(2026, 12, 3, 17, 0)), at(2026, 12, 4, 9, 0));
        assert_eq!(next("30 2,14 * * *", at(2026, 12, 3, 14, 30)), at(2026, 12, 4, 2, 30));
        // Midnight and the last minute of the day.
        assert_eq!(next("0 0 * * *", at(2026, 12, 3, 23, 59)), at(2026, 12, 4, 0, 0));
        assert_eq!(next("59 23 * * *", at(2026, 12, 3, 23, 58)), at(2026, 12, 3, 23, 59));
        assert_eq!(next("59 23 * * *", at(2026, 12, 3, 23, 59)), at(2026, 12, 4, 23, 59));
    }

    #[test]
    fn cron_days_months_and_weekdays() {
        let t = at(2026, 12, 3, 9, 7);
        // Month ends: the 31st skips short months, the 30th skips February.
        assert_eq!(next("0 0 31 * *", t), at(2026, 12, 31, 0, 0));
        assert_eq!(next("0 0 31 * *", at(2026, 12, 31, 0, 0)), at(2027, 1, 31, 0, 0));
        assert_eq!(next("0 0 31 * *", at(2027, 1, 31, 0, 0)), at(2027, 3, 31, 0, 0));
        assert_eq!(next("0 0 30 * *", at(2027, 1, 30, 0, 0)), at(2027, 3, 30, 0, 0));
        assert_eq!(next("0 0 1 * *", at(2026, 12, 31, 23, 59)), at(2027, 1, 1, 0, 0));
        // The leap day, also across 2100, which is not a leap year.
        assert_eq!(next("0 0 29 2 *", t), at(2028, 2, 29, 0, 0));
        assert_eq!(next("0 0 29 2 *", at(2096, 2, 29, 0, 0)), at(2104, 2, 29, 0, 0));
        // Months by number, name, list and range.
        assert_eq!(next("0 12 1 3 *", t), at(2027, 3, 1, 12, 0));
        assert_eq!(next("0 12 1 MAR *", t), at(2027, 3, 1, 12, 0));
        assert_eq!(next("0 12 1 jan,jul *", at(2027, 1, 1, 12, 0)), at(2027, 7, 1, 12, 0));
        assert_eq!(next("0 12 15 6-8 *", at(2027, 8, 15, 12, 0)), at(2028, 6, 15, 12, 0));
        assert_eq!(next("0 0 1 */3 *", t), at(2027, 1, 1, 0, 0));
        // Weekdays: 0 and 7 are Sunday; names; ranges.
        assert_eq!(next("0 8 * * 1", t), at(2026, 12, 7, 8, 0));
        assert_eq!(next("0 8 * * mon-fri", at(2026, 12, 4, 8, 0)), at(2026, 12, 7, 8, 0));
        assert_eq!(next("0 8 * * 0", t), at(2026, 12, 6, 8, 0));
        assert_eq!(next("0 8 * * 7", t), at(2026, 12, 6, 8, 0));
        assert_eq!(next("0 8 * * 5-7", at(2026, 12, 5, 8, 0)), at(2026, 12, 6, 8, 0));
        assert_eq!(next("0 8 * * SAT,SUN", t), at(2026, 12, 5, 8, 0));
        // A day of month and a day of week together: either is enough.
        assert_eq!(next("0 0 13 * 5", t), at(2026, 12, 4, 0, 0));
        assert_eq!(next("0 0 13 * 5", at(2026, 12, 11, 0, 0)), at(2026, 12, 13, 0, 0));
        // With a star in one of them, both must hold.
        assert_eq!(next("0 0 */2 * 5", t), at(2026, 12, 11, 0, 0));
        // A Monday in February although no February has a 30th.
        assert_eq!(next("0 0 30 2 1", t), at(2027, 2, 1, 0, 0));
    }

    #[test]
    fn times_before_1970_still_work() {
        assert_eq!(next("every 1d", -1), 0);
        assert_eq!(next("0 0 * * *", -DAY - 1), -DAY);
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(civil(0), (1970, 1, 1));
    }

    #[test]
    fn anything_else_is_refused_with_a_reason() {
        let why = |spec: &str| Schedule::parse(spec).expect_err(spec);
        assert!(why("").contains("empty"));
        assert!(why("hourly").contains("not a schedule"));
        assert!(why("@daily").contains("not a schedule"));
        assert!(why("every 5").contains("needs a unit"));
        assert!(why("every 5w").contains("needs a unit"));
        assert!(why("every m").contains("whole number"));
        assert!(why("every 1.5h").contains("whole number"));
        assert!(why("every -5m").contains("whole number"));
        assert!(why("every +5m").contains("whole number"));
        assert!(why("every 0s").contains("at least 1"));
        assert!(why("every 367d").contains("at most 366 days"));
        assert!(why("every 99999999999999999d").contains("at most 366 days"));
        assert!(why("every 5 m").contains("one period"));
        assert!(why("daily").contains("one time"));
        assert!(why("daily 8:30").contains("HH:MM"));
        assert!(why("daily 24:00").contains("HH:MM"));
        assert!(why("daily 08:60").contains("HH:MM"));
        assert!(why("daily 0830").contains("HH:MM"));
        assert!(why("daily 08:30 UTC extra").contains("one time"));
        assert!(why("* * * *").contains("not a schedule"));
        assert!(why("* * * * * *").contains("not a schedule"));
        assert!(why("60 * * * *").contains("minute `60` is outside 0 to 59"));
        assert!(why("* 24 * * *").contains("hour `24`"));
        assert!(why("* * 0 * *").contains("day of month `0`"));
        assert!(why("* * 32 * *").contains("day of month `32`"));
        assert!(why("* * * 13 *").contains("month `13`"));
        assert!(why("* * * * 8").contains("day of week `8`"));
        assert!(why("* * * foo *").contains("cannot read month `foo`"));
        assert!(why("*/0 * * * *").contains("step"));
        assert!(why("*/x * * * *").contains("step"));
        assert!(why("30-10 * * * *").contains("backwards"));
        assert!(why("1,,2 * * * *").contains("cannot read minute"));
        assert!(why("0 0 31 2 *").contains("never run"));
        assert!(why("0 0 30,31 2 *").contains("never run"));
        assert!(why("0 0 31 4,6,9,11 *").contains("never run"));
    }

    fn no_run(_: &mut crate::run::Env, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn job(script: &'static str, schedule: Option<&'static str>) -> JobDef {
        JobDef { script, doc: "", run: no_run, schedule, late: false }
    }

    fn db() -> Sqlite {
        let mut c = Sqlite::memory();
        c.batch(&crate::sysschema::system_schema(Dialect::Sqlite)).unwrap();
        c
    }

    fn ints(c: &mut Sqlite, sql: &str) -> Vec<i64> {
        c.query(sql, &[]).unwrap().iter().map(|r| if let Val::Int(n) = r[0] { n } else { -1 }).collect()
    }

    const MAX: i64 = 5;

    #[test]
    fn a_due_schedule_queues_its_job_once_and_moves_on() {
        let mut c = db();
        let jobs = [job("billing/sweep", Some("every 1s")), job("billing/deliver", None), job("reports/nightly", Some("daily 03:00"))];
        let t0 = at(2026, 12, 3, 9, 0) + 400;
        let scheds = sync(&mut c, &jobs, t0).unwrap();
        assert_eq!(scheds.len(), 2);
        // Nothing runs at start: the first due time is the next one.
        assert_eq!(next_due(&mut c).unwrap(), Some(t0 + 600));
        assert_eq!(queue_due(&mut c, &scheds, t0, MAX).unwrap(), (0, Some(t0 + 600)));
        assert_eq!(list(&mut c).unwrap()[0].last, LastRun::Never);
        // One tick: one job, and asking again at the same time adds nothing.
        let t1 = t0 + 600;
        assert_eq!(queue_due(&mut c, &scheds, t1, MAX).unwrap(), (1, Some(t1 + 1000)));
        assert_eq!(queue_due(&mut c, &scheds, t1, MAX).unwrap(), (0, Some(t1 + 1000)));
        assert_eq!(queue_due(&mut c, &scheds, t1 + 999, MAX).unwrap(), (0, Some(t1 + 1000)));
        assert_eq!(ints(&mut c, "SELECT run_at_ms FROM kumi_jobs WHERE script = 'billing/sweep' AND payload = '{}'"), [t1]);
        let row = &list(&mut c).unwrap()[0];
        assert_eq!(
            (row.script.as_str(), row.spec.as_str(), row.next_ms, row.last_ms, row.last),
            ("billing/sweep", "every 1s", t1 + 1000, Some(t1), LastRun::Waiting)
        );
        // The worker finishes the run; each later tick queues exactly one more, and the queue
        // keeps one finished row for the schedule, not one per run.
        let mut ran_at = t1;
        for tick in 1..=5 {
            c.exec("UPDATE kumi_jobs SET done_ms = run_at_ms + 3 WHERE done_ms IS NULL", &[]).unwrap();
            assert_eq!(list(&mut c).unwrap()[0].last, LastRun::Done(ran_at + 3));
            let now = t1 + tick * 1000 + 250;
            assert_eq!(queue_due(&mut c, &scheds, now, MAX).unwrap(), (1, Some(t1 + (tick + 1) * 1000)));
            assert_eq!(ints(&mut c, "SELECT run_at_ms FROM kumi_jobs"), [now]);
            ran_at = now;
        }
        // The daily one was never due in all this.
        let daily = &list(&mut c).unwrap()[1];
        assert_eq!((daily.script.as_str(), daily.next_ms, daily.last), ("reports/nightly", at(2026, 12, 4, 3, 0), LastRun::Never));
    }

    #[test]
    fn many_missed_times_run_once_and_a_restart_repeats_nothing() {
        let mut c = db();
        let jobs = [job("reports/nightly", Some("daily 03:00")), job("billing/sweep", Some("*/5 * * * *"))];
        let t0 = at(2026, 12, 3, 9, 2);
        let scheds = sync(&mut c, &jobs, t0).unwrap();
        // The server is down for four days, then starts again.
        let t1 = at(2026, 12, 7, 14, 31);
        let scheds2 = sync(&mut c, &jobs, t1).unwrap();
        assert_eq!(scheds, scheds2);
        assert_eq!(next_due(&mut c).unwrap(), Some(at(2026, 12, 3, 9, 5)));
        assert_eq!(queue_due(&mut c, &scheds, t1, MAX).unwrap(), (2, Some(at(2026, 12, 7, 14, 35))));
        assert_eq!(ints(&mut c, "SELECT COUNT(*) FROM kumi_jobs"), [2]);
        c.exec("UPDATE kumi_jobs SET done_ms = ?1", &[Val::Int(t1 + 5)]).unwrap();
        // Another restart a minute later: nothing is due, nothing is queued, nothing moved.
        let t2 = t1 + MINUTE;
        sync(&mut c, &jobs, t2).unwrap();
        assert_eq!(queue_due(&mut c, &scheds, t2, MAX).unwrap(), (0, Some(at(2026, 12, 7, 14, 35))));
        assert_eq!(ints(&mut c, "SELECT COUNT(*) FROM kumi_jobs"), [2]);
        let rows = list(&mut c).unwrap();
        assert_eq!((rows[0].next_ms, rows[0].last_ms, rows[0].last), (at(2026, 12, 7, 14, 35), Some(t1), LastRun::Done(t1 + 5)));
        assert_eq!((rows[1].next_ms, rows[1].last_ms), (at(2026, 12, 8, 3, 0), Some(t1)));
    }

    #[test]
    fn a_run_still_waiting_is_not_queued_again() {
        let mut c = db();
        let jobs = [job("billing/sweep", Some("every 1m"))];
        let t0 = at(2026, 12, 3, 9, 0);
        let scheds = sync(&mut c, &jobs, t0).unwrap();
        assert_eq!(queue_due(&mut c, &scheds, t0 + MINUTE, MAX).unwrap().0, 1);
        // The run failed once and waits for its retry while the next time comes round.
        c.exec("UPDATE kumi_jobs SET attempts = 1, error = 'internal: disk full'", &[]).unwrap();
        assert_eq!(queue_due(&mut c, &scheds, t0 + 2 * MINUTE, MAX).unwrap(), (0, Some(t0 + 3 * MINUTE)));
        let row = &list(&mut c).unwrap()[0];
        assert_eq!((row.last, row.last_error.as_deref(), row.last_ms), (LastRun::Waiting, Some("internal: disk full"), Some(t0 + MINUTE)));
        // It gives up: the failed row stays as evidence and the schedule runs again.
        c.exec("UPDATE kumi_jobs SET attempts = 5", &[]).unwrap();
        assert_eq!(list(&mut c).unwrap()[0].last, LastRun::Failed);
        assert_eq!(queue_due(&mut c, &scheds, t0 + 3 * MINUTE, MAX).unwrap().0, 1);
        assert_eq!(ints(&mut c, "SELECT attempts FROM kumi_jobs ORDER BY id"), [5, 0]);
        assert_eq!(list(&mut c).unwrap()[0].last, LastRun::Waiting);
    }

    #[test]
    fn a_changed_schedule_is_planned_again_and_a_removed_one_goes() {
        let mut c = db();
        let t0 = at(2026, 12, 3, 9, 2);
        sync(&mut c, &[job("a/one", Some("daily 03:00")), job("a/two", Some("every 1h"))], t0).unwrap();
        c.exec("UPDATE kumi_schedules SET last_ms = 77 WHERE script = 'a/two'", &[]).unwrap();
        let t1 = t0 + 10 * MINUTE;
        let scheds = sync(
            &mut c,
            &[job("a/one", Some("daily 12:00")), job("a/two", Some("every 1h")), job("a/three", Some("every 30m")), job("a/bad", Some("whenever"))],
            t1,
        )
        .unwrap();
        assert_eq!(scheds.iter().map(|(s, _)| *s).collect::<Vec<_>>(), ["a/one", "a/two", "a/three"]);
        let rows = list(&mut c).unwrap();
        assert_eq!(
            rows.iter().map(|r| (r.script.as_str(), r.spec.as_str(), r.next_ms, r.last_ms)).collect::<Vec<_>>(),
            [
                ("a/one", "daily 12:00", at(2026, 12, 3, 12, 0), None),
                ("a/three", "every 30m", at(2026, 12, 3, 9, 30), None),
                ("a/two", "every 1h", at(2026, 12, 3, 10, 0), Some(77)),
            ]
        );
        sync(&mut c, &[job("a/two", None)], t1).unwrap();
        assert!(list(&mut c).unwrap().is_empty());
        assert_eq!(next_due(&mut c).unwrap(), None);
        assert_eq!(queue_due(&mut c, &Schedules::new(), t1, MAX).unwrap(), (0, None));
    }

    #[test]
    fn a_schedule_planned_by_a_clock_that_ran_ahead_is_brought_back() {
        let mut c = db();
        let jobs = [job("billing/sweep", Some("every 1h")), job("billing/report", Some("daily 03:00"))];
        let t0 = at(2026, 12, 3, 9, 20);
        // The clock stood a year ahead when the schedules were planned.
        let scheds = sync(&mut c, &jobs, t0 + 365 * 24 * 60 * MINUTE).unwrap();
        assert!(next_due(&mut c).unwrap().unwrap() > t0 + 364 * 24 * 60 * MINUTE);
        // Corrected, and the server starts again: both are due at their next time by this clock.
        sync(&mut c, &jobs, t0).unwrap();
        let rows = list(&mut c).unwrap();
        assert_eq!(
            rows.iter().map(|r| (r.script.as_str(), r.next_ms)).collect::<Vec<_>>(),
            [("billing/report", at(2026, 12, 4, 3, 0)), ("billing/sweep", at(2026, 12, 3, 10, 0))]
        );
        // One due time ahead is left alone: another server whose clock is a moment ahead may
        // have run the 10:00 turn already and moved the schedule on to 11:00.
        c.exec("UPDATE kumi_schedules SET next_ms = ?1 WHERE script = 'billing/sweep'", &[Val::Int(at(2026, 12, 3, 11, 0))]).unwrap();
        sync(&mut c, &jobs, at(2026, 12, 3, 9, 59)).unwrap();
        assert_eq!(list(&mut c).unwrap()[1].next_ms, at(2026, 12, 3, 11, 0));
        // And a schedule that is due, or was missed, is never touched.
        c.exec("UPDATE kumi_schedules SET next_ms = ?1 WHERE script = 'billing/sweep'", &[Val::Int(t0 - 5 * 60 * MINUTE)]).unwrap();
        sync(&mut c, &jobs, t0).unwrap();
        assert_eq!(queue_due(&mut c, &scheds, t0, MAX).unwrap().0, 1);
    }

    #[test]
    fn two_servers_on_one_database_queue_a_due_job_once() {
        let mut c = db();
        let jobs = [job("billing/sweep", Some("every 1m"))];
        let t0 = at(2026, 12, 3, 9, 0);
        sync(&mut c, &jobs, t0).unwrap();
        // The other server moved the schedule on between this one's read and its write.
        c.begin(true).unwrap();
        assert_eq!(advance(&mut c, "billing/sweep", t0 + MINUTE, t0 + 2 * MINUTE, None, t0 + MINUTE, MAX).unwrap(), 1);
        assert_eq!(advance(&mut c, "billing/sweep", t0 + MINUTE, t0 + 2 * MINUTE, None, t0 + MINUTE, MAX).unwrap(), 0);
        c.commit().unwrap();
        assert_eq!(ints(&mut c, "SELECT COUNT(*) FROM kumi_jobs"), [1]);
    }

    #[test]
    fn timezone_schedules_follow_dst_transitions() {
        let s = Schedule::parse("daily 05:00 Europe/Copenhagen").unwrap();
        // Winter (CET = UTC+1): 05:00 Copenhagen = 04:00 UTC.
        assert_eq!(s.next_after(at(2026, 1, 15, 3, 59)), at(2026, 1, 15, 4, 0));
        // Summer (CEST = UTC+2): 05:00 Copenhagen = 03:00 UTC.
        assert_eq!(s.next_after(at(2026, 7, 15, 2, 59)), at(2026, 7, 15, 3, 0));
        // Across spring-forward (2026-03-29 in Copenhagen): 23h between 05:00 CET and 05:00 CEST.
        assert_eq!(s.next_after(at(2026, 3, 28, 4, 0)), at(2026, 3, 29, 3, 0));
        // Across fall-back (2026-10-25 in Copenhagen): 25h between 05:00 CEST and 05:00 CET.
        assert_eq!(s.next_after(at(2026, 10, 24, 3, 0)), at(2026, 10, 25, 4, 0));
        // 5-field cron with zone also works; unknown zone is refused.
        let monday = Schedule::parse("0 8 * * mon Europe/Copenhagen").unwrap();
        assert_eq!(monday.next_after(at(2026, 7, 12, 23, 0)), at(2026, 7, 13, 6, 0));
        assert!(Schedule::parse("daily 05:00 Mars/Olympus").unwrap_err().contains("unknown time zone"));
    }

    #[test]
    fn schedule_filter_controls_which_schedules_fire_without_pruning_other_nodes() {
        let mut c = db();
        let jobs = [job("billing/sweep", Some("every 1h")), job("billing/report", Some("daily 03:00")), job("billing/manual", None)];
        let t0 = at(2026, 12, 3, 9, 0);
        // Full sync installs both scheduled jobs.
        let all = sync_filtered_with_default(&mut c, &jobs, t0, Some("all"), false).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(list(&mut c).unwrap().len(), 2);
        // `off` / `none` returns zero active schedules and preserves DB rows for other nodes.
        assert!(sync_filtered_with_default(&mut c, &jobs, t0, Some("off"), false).unwrap().is_empty());
        assert!(sync_filtered_with_default(&mut c, &jobs, t0, Some("none"), false).unwrap().is_empty());
        assert_eq!(list(&mut c).unwrap().len(), 2);
        // Subset filter returns only the named scheduled job and preserves other DB rows.
        let sub = sync_filtered_with_default(&mut c, &jobs, t0, Some("billing/report"), false).unwrap();
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].0, "billing/report");
        assert_eq!(list(&mut c).unwrap().len(), 2);
        // Unknown or unscheduled job names fail loudly.
        let err = sync_filtered_with_default(&mut c, &jobs, t0, Some("billing/typo"), false).unwrap_err().0;
        assert!(err.contains("billing/typo") && err.contains("billing/sweep"), "{err}");
        let err = sync_filtered_with_default(&mut c, &jobs, t0, Some("billing/manual"), false).unwrap_err().0;
        assert!(err.contains("billing/manual"), "{err}");
        // App-level default off: unset KUMI_SCHEDULES activates nothing, while explicit `all` overrides it.
        assert!(sync_filtered_with_default(&mut c, &jobs, t0, None, true).unwrap().is_empty());
        assert_eq!(sync_filtered_with_default(&mut c, &jobs, t0, Some("all"), true).unwrap().len(), 2);
    }

    #[test]
    fn paused_schedule_is_skipped_until_resumed_at_next_future_slot() {
        let mut c = db();
        let jobs = [job("billing/sweep", Some("every 1h"))];
        let t0 = at(2026, 12, 3, 9, 0);
        let scheds = sync(&mut c, &jobs, t0).unwrap();
        assert!(pause(&mut c, "billing/sweep", t0).unwrap());
        assert!(!pause(&mut c, "billing/sweep", t0).unwrap(), "pausing twice is a no-op");
        assert_eq!(next_due(&mut c).unwrap(), None);
        // Even 3 hours past due, a paused schedule queues nothing.
        assert_eq!(queue_due(&mut c, &scheds, t0 + 3 * 60 * MINUTE, MAX).unwrap(), (0, None));
        assert_eq!(ints(&mut c, "SELECT COUNT(*) FROM kumi_jobs"), [0]);
        assert!(list(&mut c).unwrap()[0].paused.is_some());
        // Resuming at 12:15 moves next_ms to 13:00 instead of firing the stale 10:00 run immediately.
        let t_resume = at(2026, 12, 3, 12, 15);
        assert!(resume(&mut c, "billing/sweep", "every 1h", t_resume).unwrap());
        assert_eq!(next_due(&mut c).unwrap(), Some(at(2026, 12, 3, 13, 0)));
        assert_eq!(queue_due(&mut c, &scheds, t_resume, MAX).unwrap().0, 0);
        assert_eq!(queue_due(&mut c, &scheds, at(2026, 12, 3, 13, 0), MAX).unwrap().0, 1);
    }
}
