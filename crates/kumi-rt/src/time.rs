//! Dates and times as a script sees them: `Date` (a calendar day) and `DateTime` (an instant,
//! in UTC). Both are small values that compare, subtract and print; neither can panic, and
//! neither knows a time zone other than UTC. "Now" is not here: a script gets it as `cx.now`
//! and turns it into a value with `DateTime::from_ms(cx.now)` or `Date::from_ms(cx.now)`.
//!
//! Text forms, which are also what JSON carries and what SQLite stores:
//! `2026-12-04` for a date and `2026-12-04T09:30:00.000Z` for a time, always with
//! milliseconds and the `Z`, so that the texts sort the way the instants do.
use std::fmt;

const MS_PER_DAY: i64 = 86_400_000;
/// 0001-01-01 and 9999-12-31 as days since 1970-01-01: the years a text form has four digits for.
const MIN_DAY: i64 = -719_162;
const MAX_DAY: i64 = 2_932_896;

/// A calendar day. Compares by time (`a < b`), and prints as `2026-12-04`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    /// Days since 1970-01-01.
    day: i32,
}

/// An instant, to the millisecond, in UTC. Compares by time, and prints as
/// `2026-12-04T09:30:00.000Z`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    /// Unix milliseconds.
    ms: i64,
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// Exactly `n` ASCII digits as a number.
fn digits(s: &str, n: usize) -> Option<i64> {
    if s.len() != n || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

impl Date {
    /// The day `year`-`month`-`day`, when there is such a day in the years 1 to 9999.
    pub fn new(year: i64, month: i64, day: i64) -> Option<Date> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        Some(Date { day: days_from_civil(year, month, day) as i32 })
    }
    /// Read `2026-12-04`. Nothing else is a date: no other order, no two-digit year.
    pub fn parse(text: &str) -> Option<Date> {
        let b = text.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        Date::new(digits(&text[0..4], 4)?, digits(&text[5..7], 2)?, digits(&text[8..10], 2)?)
    }
    /// The UTC day that holds the instant `ms` (Unix milliseconds), as `cx.now` gives it.
    pub fn from_ms(ms: i64) -> Date {
        Date::from_day(ms.div_euclid(MS_PER_DAY))
    }
    fn from_day(day: i64) -> Date {
        Date { day: day.clamp(MIN_DAY, MAX_DAY) as i32 }
    }
    pub fn year(self) -> i64 {
        civil_from_days(self.day as i64).0
    }
    /// 1 to 12.
    pub fn month(self) -> i64 {
        civil_from_days(self.day as i64).1
    }
    /// 1 to 31.
    pub fn day(self) -> i64 {
        civil_from_days(self.day as i64).2
    }
    /// 1 for Monday to 7 for Sunday.
    pub fn weekday(self) -> i64 {
        (self.day as i64 + 3).rem_euclid(7) + 1
    }
    /// The day `days` later (earlier when negative). Stops at the first and the last day
    /// there is (0001-01-01, 9999-12-31) instead of failing.
    pub fn plus_days(self, days: i64) -> Date {
        Date::from_day((self.day as i64).saturating_add(days))
    }
    /// How many days `self` is after `earlier`; negative when it is before.
    pub fn days_since(self, earlier: Date) -> i64 {
        self.day as i64 - earlier.day as i64
    }
    /// The instant this day starts, in Unix milliseconds (UTC).
    pub fn start_ms(self) -> i64 {
        self.day as i64 * MS_PER_DAY
    }
    /// The instant this day starts (UTC).
    pub fn start(self) -> DateTime {
        DateTime { ms: self.start_ms() }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = civil_from_days(self.day as i64);
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

impl DateTime {
    /// The instant `ms` Unix milliseconds, as `cx.now` gives it. Kept within the years 1 to 9999.
    pub fn from_ms(ms: i64) -> DateTime {
        DateTime { ms: ms.clamp(MIN_DAY * MS_PER_DAY, (MAX_DAY + 1) * MS_PER_DAY - 1) }
    }
    /// Read `2026-12-04T09:30:00Z`: a date, `T` or a space, hours and minutes, then optionally
    /// seconds, a fraction, and `Z` or an offset (`+02:00`, `-0330`, `+07`). Without `Z` or an
    /// offset the time is taken as UTC; with an offset it is converted to UTC. A fraction is
    /// cut to milliseconds.
    pub fn parse(text: &str) -> Option<DateTime> {
        if text.len() < 16 || !text.is_ascii() {
            return None;
        }
        let date = Date::parse(&text[0..10])?;
        let b = text.as_bytes();
        if (b[10] != b'T' && b[10] != b' ' && b[10] != b't') || b[13] != b':' {
            return None;
        }
        let (hour, minute) = (digits(&text[11..13], 2)?, digits(&text[14..16], 2)?);
        let mut rest = &text[16..];
        let (mut second, mut milli) = (0, 0);
        if let Some(r) = rest.strip_prefix(':') {
            second = digits(r.get(0..2)?, 2)?;
            rest = &r[2..];
            if let Some(r) = rest.strip_prefix('.') {
                let n = r.bytes().take_while(|c| c.is_ascii_digit()).count();
                if n == 0 {
                    return None;
                }
                let frac = &r[..n.min(3)];
                milli = digits(frac, frac.len())? * [100, 10, 1][frac.len() - 1];
                rest = &r[n..];
            }
        }
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let offset_ms = match rest {
            "" | "Z" | "z" => 0,
            _ => {
                let sign = match rest.as_bytes()[0] {
                    b'+' => 1,
                    b'-' => -1,
                    _ => return None,
                };
                // The shapes an offset has: `hh`, `hhmm`, `hh:mm`, `hhmmss`, `hh:mm:ss`. (The
                // colons used to be dropped wherever they stood, so `+0:200` and `+1:2:3:4`
                // were offsets too.)
                let o = &rest[1..];
                let part = |at: usize| digits(o.get(at..at + 2)?, 2);
                let colon = |at: usize| o.as_bytes().get(at) == Some(&b':');
                let (h, m, s) = match o.len() {
                    2 => (part(0)?, 0, 0),
                    4 => (part(0)?, part(2)?, 0),
                    5 if colon(2) => (part(0)?, part(3)?, 0),
                    6 => (part(0)?, part(2)?, part(4)?),
                    8 if colon(2) && colon(5) => (part(0)?, part(3)?, part(6)?),
                    _ => return None,
                };
                if h > 18 || m > 59 || s > 59 {
                    return None;
                }
                sign * (h * 3_600_000 + m * 60_000 + s * 1000)
            }
        };
        let ms = date.start_ms() + hour * 3_600_000 + minute * 60_000 + second * 1000 + milli - offset_ms;
        // An offset may not carry the instant out of the years there are.
        (DateTime::from_ms(ms).ms == ms).then_some(DateTime { ms })
    }
    /// Unix milliseconds: what `cx.now` and an `int` column of times hold.
    pub fn ms(self) -> i64 {
        self.ms
    }
    /// The UTC day this instant is in.
    pub fn date(self) -> Date {
        Date::from_ms(self.ms)
    }
    /// UTC calendar year.
    pub fn year(self) -> i64 {
        self.date().year()
    }
    /// UTC month, 1 to 12.
    pub fn month(self) -> i64 {
        self.date().month()
    }
    /// UTC day of month, 1 to 31.
    pub fn day(self) -> i64 {
        self.date().day()
    }
    /// UTC weekday: 1 for Monday to 7 for Sunday.
    pub fn weekday(self) -> i64 {
        self.date().weekday()
    }
    /// 0 to 23, UTC.
    pub fn hour(self) -> i64 {
        self.ms.rem_euclid(MS_PER_DAY) / 3_600_000
    }
    pub fn minute(self) -> i64 {
        self.ms.rem_euclid(3_600_000) / 60_000
    }
    pub fn second(self) -> i64 {
        self.ms.rem_euclid(60_000) / 1000
    }
    /// View this instant at a fixed UTC offset in minutes (e.g. `60` for `+01:00`, `-300` for `-05:00`).
    /// Offsets are clamped to `-18:00..=+18:00` so this never panics.
    pub fn in_offset(self, offset_mins: i64) -> LocalDateTime {
        let offset_mins = offset_mins.clamp(-18 * 60, 18 * 60);
        LocalDateTime { utc: self, offset_mins }
    }
    /// View this instant in a named IANA time zone (e.g. `"Europe/Copenhagen"`, `"America/New_York"`,
    /// `"Asia/Bangkok"`, `"UTC"`), applying standard DST rules. Returns `None` for unknown zone names.
    pub fn in_tz(self, tz: &str) -> Option<LocalDateTime> {
        let offset_mins = tz_offset_mins(tz, self.ms)?;
        Some(LocalDateTime { utc: self, offset_mins })
    }
    /// Build a UTC `DateTime` from local wall-clock parts and a fixed UTC offset in minutes.
    pub fn from_local(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64, offset_mins: i64) -> Option<DateTime> {
        if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) || !(-18 * 60..=18 * 60).contains(&offset_mins) {
            return None;
        }
        let date = Date::new(year, month, day)?;
        let ms = date.start_ms() + hour * 3_600_000 + minute * 60_000 + second * 1000 - offset_mins * 60_000;
        (DateTime::from_ms(ms).ms == ms).then_some(DateTime { ms })
    }
    /// Build a UTC `DateTime` from local wall-clock parts in a named IANA time zone (e.g. `"Europe/Copenhagen"`).
    pub fn from_tz_local(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64, tz: &str) -> Option<DateTime> {
        if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) {
            return None;
        }
        let date = Date::new(year, month, day)?;
        let wall_ms = date.start_ms() + hour * 3_600_000 + minute * 60_000 + second * 1000;
        // Two-pass fixed-point resolves standard vs DST offset accurately across transitions.
        let off1 = tz_offset_mins(tz, wall_ms)?;
        let off2 = tz_offset_mins(tz, wall_ms - off1 * 60_000)?;
        DateTime::from_local(year, month, day, hour, minute, second, off2)
    }
    /// The instant `ms` milliseconds later (earlier when negative), kept within the years 1 to 9999.
    pub fn plus_ms(self, ms: i64) -> DateTime {
        DateTime::from_ms(self.ms.saturating_add(ms))
    }
    /// How many milliseconds `self` is after `earlier`; negative when it is before.
    pub fn ms_since(self, earlier: DateTime) -> i64 {
        self.ms - earlier.ms
    }
    /// Format as canonical UTC ISO-8601 with milliseconds (`2026-12-04T09:30:00.000Z`).
    pub fn to_iso_ms(self) -> String {
        self.to_string()
    }
}

/// A `DateTime` viewed at a UTC offset (or IANA time zone via [`DateTime::in_tz`]).
/// Prints as ISO-8601 with offset (`2026-07-04T11:30:00+02:00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    utc: DateTime,
    offset_mins: i64,
}

impl LocalDateTime {
    fn shifted_ms(self) -> i64 {
        self.utc.ms.saturating_add(self.offset_mins * 60_000)
    }
    /// The underlying UTC instant.
    pub fn utc(self) -> DateTime {
        self.utc
    }
    /// The offset from UTC in minutes (e.g. `120` for `+02:00`).
    pub fn offset_mins(self) -> i64 {
        self.offset_mins
    }
    /// The local calendar day.
    pub fn date(self) -> Date {
        Date::from_ms(self.shifted_ms())
    }
    pub fn year(self) -> i64 {
        self.date().year()
    }
    /// 1 to 12.
    pub fn month(self) -> i64 {
        self.date().month()
    }
    /// 1 to 31.
    pub fn day(self) -> i64 {
        self.date().day()
    }
    /// 1 for Monday to 7 for Sunday.
    pub fn weekday(self) -> i64 {
        self.date().weekday()
    }
    /// 0 to 23, local time.
    pub fn hour(self) -> i64 {
        self.shifted_ms().rem_euclid(MS_PER_DAY) / 3_600_000
    }
    /// 0 to 59, local time.
    pub fn minute(self) -> i64 {
        self.shifted_ms().rem_euclid(3_600_000) / 60_000
    }
    /// 0 to 59, local time.
    pub fn second(self) -> i64 {
        self.shifted_ms().rem_euclid(60_000) / 1000
    }
    /// Local date as `YYYY-MM-DD`.
    pub fn format_date(self) -> String {
        self.date().to_string()
    }
    /// Local clock time as `HH:MM`.
    pub fn format_hm(self) -> String {
        format!("{:02}:{:02}", self.hour(), self.minute())
    }
    /// Local date and time as `YYYY-MM-DD HH:MM`.
    pub fn format_ymd_hm(self) -> String {
        format!("{} {:02}:{:02}", self.date(), self.hour(), self.minute())
    }
}

impl fmt::Display for LocalDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.offset_mins >= 0 { '+' } else { '-' };
        let abs = self.offset_mins.abs();
        write!(f, "{}T{:02}:{:02}:{:02}{}{:02}:{:02}", self.date(), self.hour(), self.minute(), self.second(), sign, abs / 60, abs % 60)
    }
}

fn last_sunday(year: i64, month: i64) -> Date {
    let last = days_in_month(year, month);
    let d = Date::new(year, month, last).unwrap_or(Date { day: 0 });
    let back = d.weekday() % 7;
    Date::new(year, month, last - back).unwrap_or(d)
}

fn nth_sunday(year: i64, month: i64, n: i64) -> Date {
    let first = Date::new(year, month, 1).unwrap_or(Date { day: 0 });
    let first_sun = 1 + (7 - first.weekday());
    Date::new(year, month, first_sun + (n - 1) * 7).unwrap_or(first)
}

fn eu_dst(utc_ms: i64) -> bool {
    let y = Date::from_ms(utc_ms).year();
    let start = last_sunday(y, 3).start_ms() + 3_600_000; // 01:00 UTC
    let end = last_sunday(y, 10).start_ms() + 3_600_000; // 01:00 UTC
    utc_ms >= start && utc_ms < end
}

fn us_dst(utc_ms: i64, std_mins: i64) -> bool {
    let y = Date::from_ms(utc_ms.saturating_add(std_mins * 60_000)).year();
    let start = nth_sunday(y, 3, 2).start_ms() + (2 * 60 - std_mins) * 60_000;
    let end = nth_sunday(y, 11, 1).start_ms() + (2 * 60 - (std_mins + 60)) * 60_000;
    utc_ms >= start && utc_ms < end
}

/// UTC offset in minutes for common IANA time zones at `utc_ms` (Unix milliseconds),
/// including standard DST transitions (EU, US/Canada, Australia, New Zealand).
/// Returns `None` for unrecognized zone names.
pub fn tz_offset_mins(tz: &str, utc_ms: i64) -> Option<i64> {
    match tz {
        "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT" => Some(0),
        "Europe/London" | "Europe/Dublin" | "Europe/Lisbon" => Some(if eu_dst(utc_ms) { 60 } else { 0 }),
        "Europe/Copenhagen" | "Europe/Berlin" | "Europe/Paris" | "Europe/Amsterdam" | "Europe/Stockholm" | "Europe/Oslo" | "Europe/Madrid" | "Europe/Rome"
        | "Europe/Brussels" | "Europe/Vienna" | "Europe/Zurich" | "Europe/Warsaw" | "Europe/Prague" | "Europe/Budapest" | "Europe/Belgrade" => {
            Some(if eu_dst(utc_ms) { 120 } else { 60 })
        }
        "Europe/Helsinki" | "Europe/Athens" | "Europe/Tallinn" | "Europe/Riga" | "Europe/Vilnius" | "Europe/Bucharest" | "Europe/Sofia" => {
            Some(if eu_dst(utc_ms) { 180 } else { 120 })
        }
        "America/New_York" | "America/Toronto" => Some(if us_dst(utc_ms, -300) { -240 } else { -300 }),
        "America/Chicago" => Some(if us_dst(utc_ms, -360) { -300 } else { -360 }),
        "America/Denver" => Some(if us_dst(utc_ms, -420) { -360 } else { -420 }),
        "America/Los_Angeles" | "America/Vancouver" => Some(if us_dst(utc_ms, -480) { -420 } else { -480 }),
        "Asia/Dubai" => Some(240),
        "Asia/Kolkata" => Some(330),
        "Asia/Bangkok" | "Asia/Ho_Chi_Minh" | "Asia/Jakarta" => Some(420),
        "Asia/Singapore" | "Asia/Shanghai" | "Asia/Hong_Kong" | "Asia/Taipei" => Some(480),
        "Asia/Tokyo" | "Asia/Seoul" => Some(540),
        "Australia/Sydney" | "Australia/Melbourne" => {
            let y = Date::from_ms(utc_ms.saturating_add(600 * 60_000)).year();
            // First Sunday of April 03:00 AEDT (+660) -> 02:00 AEST; first Sunday of October 02:00 AEST (+600) -> 03:00 AEDT
            let end = nth_sunday(y, 4, 1).start_ms() + (3 * 60 - 660) * 60_000;
            let start = nth_sunday(y, 10, 1).start_ms() + (2 * 60 - 600) * 60_000;
            Some(if utc_ms < end || utc_ms >= start { 660 } else { 600 })
        }
        "Pacific/Auckland" => {
            let y = Date::from_ms(utc_ms.saturating_add(720 * 60_000)).year();
            let end = nth_sunday(y, 4, 1).start_ms() + (3 * 60 - 780) * 60_000;
            let start = last_sunday(y, 9).start_ms() + (2 * 60 - 720) * 60_000;
            Some(if utc_ms < end || utc_ms >= start { 780 } else { 720 })
        }
        _ => None,
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = self.ms.rem_euclid(MS_PER_DAY);
        write!(f, "{}T{:02}:{:02}:{:02}.{:03}Z", self.date(), t / 3_600_000, t % 3_600_000 / 60_000, t % 60_000 / 1000, t % 1000)
    }
}

/// Append a date or a time as a JSON string. Their text forms hold nothing that needs an escape.
pub fn json_into(out: &mut String, value: &dyn fmt::Display) {
    use fmt::Write;
    out.push('"');
    let _ = write!(out, "{value}");
    out.push('"');
}

/// Append a date or a time, or `null`.
pub fn opt_json_into<T: fmt::Display>(out: &mut String, value: &Option<T>) {
    match value {
        Some(v) => json_into(out, v),
        None => out.push_str("null"),
    }
}

/// Append a date as a page shows it: `2026-12-04` (or active `[locale]` `date_format`).
pub fn date_into(out: &mut String, d: Date) {
    crate::fmt::date_ymd_into(out, d.year(), d.month() as u8, d.day() as u8);
}

/// Append a time as a page shows it: `2026-12-04 09:30` (UTC, or active `[locale]` time zone and date format).
pub fn datetime_into(out: &mut String, t: DateTime) {
    crate::fmt::datetime_into(out, t.ms);
}

/// Append a `DateTime`'s calendar day in the active `[locale]` time zone and `date_format`.
pub fn datetime_date_into(out: &mut String, t: DateTime) {
    crate::fmt::date_into(out, t.ms);
}

/// Append a time in full, for a `<time datetime="...">` attribute: `2026-12-04T09:30:00.000Z`.
pub fn iso_into(out: &mut String, t: DateTime) {
    use fmt::Write;
    let _ = write!(out, "{t}");
}

/// Replace `:now` (Unix ms integer) and `:today` (`'YYYY-MM-DD'` UTC date literal) in seed/fixture
/// SQL outside string literals, quoted identifiers, and comments.
pub fn expand_seed_clock(sql: &str, now_ms: i64) -> std::borrow::Cow<'_, str> {
    let b = sql.as_bytes();
    let (mut out, mut from, mut i) = (String::new(), 0, 0);
    let ends = |at: usize| !b.get(at).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
    while i < b.len() {
        // A name inside quotes or a comment is text: go on where that ends.
        let (open, close): (usize, &[u8]) = match &b[i..] {
            [b'\'', ..] => (1, b"'"),
            [b'"', ..] => (1, b"\""),
            [b'-', b'-', ..] => (2, b"\n"),
            [b'/', b'*', ..] => (2, b"*/"),
            rest => {
                // `::now` is a cast to a type of that name.
                let free = i == 0 || b[i - 1] != b':';
                let (len, value) = if free && rest.starts_with(b":now") && ends(i + 4) {
                    (4, now_ms.to_string())
                } else if free && rest.starts_with(b":today") && ends(i + 6) {
                    (6, format!("'{}'", Date::from_ms(now_ms)))
                } else {
                    i += 1;
                    continue;
                };
                out.push_str(&sql[from..i]);
                out.push_str(&value);
                i += len;
                from = i;
                continue;
            }
        };
        i = b[i + open..].windows(close.len()).position(|w| w == close).map_or(b.len(), |k| i + open + k + close.len());
    }
    if from == 0 {
        return std::borrow::Cow::Borrowed(sql);
    }
    out.push_str(&sql[from..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seed_clock_is_read_only_where_sql_is_code() {
        let at = |sql: &str| expand_seed_clock(sql, 86_400_000).into_owned();
        assert_eq!(at("VALUES (:now, :today);"), "VALUES (86400000, '1970-01-02');");
        for same in
            ["':now it''s :now'", "\":today\"", "-- :now", "/* :now */", "x::now", ":nowhere", ":now_", ":today1", "'open :now", "/* open :now", "é :no"]
        {
            assert_eq!(at(same), same);
        }
        assert_eq!(at("-- a\n:now/* ' */:now'é'':today':now"), "-- a\n86400000/* ' */86400000'é'':today'86400000");
    }

    #[test]
    fn dates_are_days_that_compare_subtract_and_print() {
        let d = Date::new(2026, 12, 4).unwrap();
        assert_eq!(d.to_string(), "2026-12-04");
        assert_eq!((d.year(), d.month(), d.day(), d.weekday()), (2026, 12, 4, 5));
        assert_eq!(Date::parse("2026-12-04"), Some(d));
        assert_eq!(Date::from_ms(1_796_342_400_000), d);
        assert_eq!(d.start_ms(), 1_796_342_400_000);
        assert_eq!(d.plus_days(28).to_string(), "2027-01-01");
        assert_eq!(d.plus_days(-4).to_string(), "2026-11-30");
        assert_eq!(Date::new(2027, 1, 1).unwrap().days_since(d), 28);
        assert_eq!(d.days_since(Date::new(2027, 1, 1).unwrap()), -28);
        assert!(d < d.plus_days(1) && d.plus_days(1) > d && d == d.plus_days(0));
        assert_eq!(Date::new(1970, 1, 1).unwrap().weekday(), 4);
        assert_eq!(Date::new(2024, 2, 29).unwrap().plus_days(1).to_string(), "2024-03-01");
        // What is not a day is not a date.
        for bad in
            ["2026-02-29", "2026-13-01", "2026-00-10", "2026-12-32", "26-12-04", "2026/12/04", "2026-12-4", "0000-01-01", "2026-12-04 ", "", "２０２６-12-04"]
        {
            assert_eq!(Date::parse(bad), None, "{bad}");
        }
        assert_eq!(Date::new(2023, 2, 29), None);
        // The ends of the calendar hold: nothing wraps and nothing panics.
        let (first, last) = (Date::parse("0001-01-01").unwrap(), Date::parse("9999-12-31").unwrap());
        assert_eq!(first.plus_days(-1), first);
        assert_eq!(last.plus_days(i64::MAX), last);
        assert_eq!(Date::from_ms(i64::MIN), first);
        assert_eq!(Date::from_ms(i64::MAX), last);
        assert_eq!(last.days_since(first), 3_652_058);
        assert_eq!((first.to_string(), last.to_string()), ("0001-01-01".to_string(), "9999-12-31".to_string()));
        // Every day of four centuries goes through its text form unchanged.
        let mut day = Date::parse("1899-12-25").unwrap();
        for _ in 0..146_100 {
            assert_eq!(Date::parse(&day.to_string()), Some(day));
            let next = day.plus_days(1);
            assert_eq!((next.days_since(day), next.weekday()), (1, day.weekday() % 7 + 1));
            day = next;
        }
    }

    #[test]
    fn times_are_instants_in_utc() {
        let t = DateTime::from_ms(1_796_376_645_123);
        assert_eq!(t.to_string(), "2026-12-04T09:30:45.123Z");
        assert_eq!((t.date().to_string(), t.hour(), t.minute(), t.second(), t.ms()), ("2026-12-04".to_string(), 9, 30, 45, 1_796_376_645_123));
        assert_eq!(DateTime::parse(&t.to_string()), Some(t));
        // The forms a browser, a JSON client and PostgreSQL write.
        let at = |text: &str| DateTime::parse(text).map(|t| t.to_string());
        assert_eq!(at("2026-12-04T09:30").as_deref(), Some("2026-12-04T09:30:00.000Z"));
        assert_eq!(at("2026-12-04T09:30:45").as_deref(), Some("2026-12-04T09:30:45.000Z"));
        assert_eq!(at("2026-12-04T09:30:45Z").as_deref(), Some("2026-12-04T09:30:45.000Z"));
        assert_eq!(at("2026-12-04 09:30:45.123456+00").as_deref(), Some("2026-12-04T09:30:45.123Z"));
        assert_eq!(at("2026-12-04 09:30:45.5+00").as_deref(), Some("2026-12-04T09:30:45.500Z"));
        assert_eq!(at("2026-12-04T09:30:45+02:00").as_deref(), Some("2026-12-04T07:30:45.000Z"));
        assert_eq!(at("2026-12-04T00:15:00-0330").as_deref(), Some("2026-12-04T03:45:00.000Z"));
        assert_eq!(at("2026-12-04T23:30:00-07").as_deref(), Some("2026-12-05T06:30:00.000Z"));
        for bad in [
            "2026-12-04",
            "2026-12-04T24:00",
            "2026-12-04T09:60",
            "2026-12-04T09:30:61",
            "2026-12-04T09:30:45.",
            "2026-12-04X09:30",
            "2026-12-04T09:30+1",
            "2026-12-04T09:30 UTC",
            "0001-01-01T00:00+01:00",
            "9999-12-31T23:59:59-01:00",
        ] {
            assert_eq!(DateTime::parse(bad), None, "{bad}");
        }
        // Arithmetic, before 1970 too, and the ends hold.
        assert_eq!(t.plus_ms(86_400_000).ms_since(t), 86_400_000);
        let early = DateTime::parse("1969-12-31T23:59:59.999Z").unwrap();
        assert_eq!((early.ms(), early.hour(), early.minute(), early.second(), early.date().to_string()), (-1, 23, 59, 59, "1969-12-31".to_string()));
        assert_eq!(DateTime::from_ms(i64::MAX).to_string(), "9999-12-31T23:59:59.999Z");
        assert_eq!(DateTime::from_ms(i64::MIN).to_string(), "0001-01-01T00:00:00.000Z");
        assert_eq!(DateTime::from_ms(i64::MAX).plus_ms(i64::MAX), DateTime::from_ms(i64::MAX));
        assert!(early < t && t > early);
        assert_eq!(Date::parse("2026-12-04").unwrap().start(), DateTime::parse("2026-12-04T00:00Z").unwrap());
        // Texts sort as the instants do, which is what lets SQLite compare them.
        assert!(early.to_string() < t.to_string() && t.to_string() < t.plus_ms(1).to_string());
        let mut s = String::new();
        json_into(&mut s, &t);
        opt_json_into(&mut s, &None::<Date>);
        opt_json_into(&mut s, &Some(t.date()));
        assert_eq!(s, "\"2026-12-04T09:30:45.123Z\"null\"2026-12-04\"");
    }

    #[test]
    fn local_time_and_iana_dst_rules() {
        // Copenhagen winter (CET = +01:00) vs summer (CEST = +02:00).
        let winter = DateTime::parse("2026-01-15T23:30:00Z").unwrap();
        let cph_w = winter.in_tz("Europe/Copenhagen").unwrap();
        assert_eq!((cph_w.year(), cph_w.month(), cph_w.day(), cph_w.hour(), cph_w.minute(), cph_w.offset_mins()), (2026, 1, 16, 0, 30, 60));
        assert_eq!(cph_w.to_string(), "2026-01-16T00:30:00+01:00");
        assert_eq!(cph_w.format_ymd_hm(), "2026-01-16 00:30");

        // EU spring forward: 2026-03-29 01:00 UTC -> +02:00.
        let before_eu = DateTime::parse("2026-03-29T00:59:59Z").unwrap().in_tz("Europe/Copenhagen").unwrap();
        let at_eu = DateTime::parse("2026-03-29T01:00:00Z").unwrap().in_tz("Europe/Copenhagen").unwrap();
        assert_eq!((before_eu.offset_mins(), before_eu.hour(), before_eu.minute()), (60, 1, 59));
        assert_eq!((at_eu.offset_mins(), at_eu.hour(), at_eu.minute()), (120, 3, 0));

        // EU fall back: 2026-10-25 01:00 UTC -> +01:00.
        let before_fb = DateTime::parse("2026-10-25T00:59:59Z").unwrap().in_tz("Europe/Copenhagen").unwrap();
        let at_fb = DateTime::parse("2026-10-25T01:00:00Z").unwrap().in_tz("Europe/Copenhagen").unwrap();
        assert_eq!((before_fb.offset_mins(), before_fb.hour()), (120, 2));
        assert_eq!((at_fb.offset_mins(), at_fb.hour()), (60, 2));

        // US spring forward: 2026-03-08 07:00 UTC (02:00 EST -> 03:00 EDT).
        let ny_std = DateTime::parse("2026-03-08T06:59:00Z").unwrap().in_tz("America/New_York").unwrap();
        let ny_dst = DateTime::parse("2026-03-08T07:00:00Z").unwrap().in_tz("America/New_York").unwrap();
        assert_eq!((ny_std.offset_mins(), ny_std.hour()), (-300, 1));
        assert_eq!((ny_dst.offset_mins(), ny_dst.hour()), (-240, 3));

        // Round-trip from_tz_local.
        let back = DateTime::from_tz_local(2026, 7, 10, 14, 15, 0, "Europe/Copenhagen").unwrap();
        assert_eq!(back.to_string(), "2026-07-10T12:15:00.000Z");
        assert_eq!(DateTime::from_tz_local(2026, 7, 10, 14, 15, 0, "Mars/Olympus"), None);

        // Fixed offset zones.
        let bkk = DateTime::parse("2026-12-09T15:00:00Z").unwrap().in_tz("Asia/Bangkok").unwrap();
        assert_eq!((bkk.offset_mins(), bkk.hour(), bkk.format_hm()), (420, 22, "22:00".to_string()));
        assert_eq!((winter.year(), winter.month(), winter.day(), winter.weekday()), (2026, 1, 15, 4));
    }
}
