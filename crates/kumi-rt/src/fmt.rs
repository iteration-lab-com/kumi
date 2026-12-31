//! Output helpers for generated HTML.
use std::cell::RefCell;
use std::sync::OnceLock;

/// App-wide formatting rules from `[locale]` in `kumi.toml`.
/// Default matches Kumi's built-in formatting: UTC, `yyyy-MM-dd`, `.` decimal, `,` thousands, no currency affix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locale {
    /// IANA time zone name (e.g. `"Europe/Copenhagen"`), `None` for UTC.
    pub time_zone: Option<String>,
    /// Decimal separator for `| money` and `| number` on floats (default `"."`).
    pub decimal: String,
    /// Thousands grouping separator for `| money` and `| number` (default `","`).
    pub thousands: String,
    /// Optional prefix for `| money` (e.g. `"$"`).
    pub currency_prefix: String,
    /// Optional suffix for `| money` (e.g. `" kr."`).
    pub currency_suffix: String,
    /// Date pattern for `| date` and `| datetime`: `"yyyy-MM-dd"` (default), `"dd/MM/yyyy"`,
    /// `"dd.MM.yyyy"`, `"dd-MM-yyyy"`, or `"MM/dd/yyyy"`.
    pub date_format: String,
}

impl Default for Locale {
    fn default() -> Locale {
        Locale {
            time_zone: None,
            decimal: ".".to_string(),
            thousands: ",".to_string(),
            currency_prefix: String::new(),
            currency_suffix: String::new(),
            date_format: "yyyy-MM-dd".to_string(),
        }
    }
}

static APP_LOCALE: OnceLock<Locale> = OnceLock::new();

thread_local! {
    static TEST_LOCALE: RefCell<Option<Locale>> = const { RefCell::new(None) };
}

/// Set the process-wide formatting locale (called by generated `main` when `[locale]` is set).
pub fn set_locale(locale: Locale) {
    let _ = APP_LOCALE.set(locale);
}

/// Temporarily override the locale on the current thread (for tests and the interpreter).
pub fn with_locale<T>(locale: Option<Locale>, f: impl FnOnce() -> T) -> T {
    let prev = TEST_LOCALE.with(|c| c.replace(locale));
    let out = f();
    TEST_LOCALE.with(|c| c.replace(prev));
    out
}

#[inline(always)]
fn active_locale<T>(f: impl FnOnce(Option<&Locale>) -> T) -> T {
    #[cfg(not(kumi_release))]
    {
        TEST_LOCALE.with(|c| {
            if let Some(local) = c.borrow().as_ref() {
                return f(Some(local));
            }
            f(APP_LOCALE.get())
        })
    }
    #[cfg(kumi_release)]
    {
        f(APP_LOCALE.get())
    }
}

/// Metadata exposed as `loop.index` (0-based), `loop.first`, and `loop.last` inside `{% for %}`.
#[derive(Clone, Copy, Debug)]
pub struct LoopMeta {
    pub index: i64,
    pub first: bool,
    pub last: bool,
}

/// Format a slice of floats as a PostgreSQL `pgvector` literal (`"[0.1,0.2,-0.3]"`).
/// Non-finite values (`NaN`, `Infinity`) are replaced with `0` so PostgreSQL never rejects them.
pub fn pg_vector(values: &[f64]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(values.len().saturating_mul(10) + 2);
    out.push('[');
    for (i, &v) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if v.is_finite() {
            let _ = write!(out, "{v}");
        } else {
            out.push('0');
        }
    }
    out.push(']');
    out
}

/// Number of complete blocks with no byte needing an escape. The fixed-width
/// reduction lets the compiler test 16 bytes at once. The result can be in the
/// middle of a UTF-8 character, so only skip bytes in a scan, never slice here.
#[inline]
pub(crate) fn clean_prefix(s: &str, special: impl Fn(u8) -> bool) -> usize {
    let mut clean = 0;
    for block in s.as_bytes().as_chunks::<16>().0 {
        if block.iter().fold(0u8, |bits, &b| bits | u8::from(special(b))) != 0 {
            break;
        }
        clean += block.len();
    }
    clean
}

/// Append `s` HTML-escaped.
#[inline]
pub fn esc(out: &mut String, s: &str) {
    // All five characters are ASCII, so cutting at a match never splits a character.
    // '&' and apostrophe differ by bit 0, '<' and '>' by bit 1. Three
    // independent comparisons let the compiler vectorize the whole block.
    let clean = clean_prefix(s, |b| (b | 1 == b'\'') | (b | 2 == b'>') | (b == b'"'));
    let mut from = 0;
    for (i, b) in s.bytes().enumerate().skip(clean) {
        let with = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            _ => continue,
        };
        if i > from {
            out.push_str(&s[from..i]);
        }
        out.push_str(with);
        from = i + 1;
    }
    if from < s.len() {
        out.push_str(&s[from..]);
    }
}

/// Append a JSON value safely inside `<script type="application/ld+json">...</script>`:
/// keeps JSON quotes intact while breaking `</` (`<\/`), `<!--` (`\u003c!--`), `-->` (`--\u003e`),
/// and JS line terminators (`\u2028`, `\u2029`) as valid JSON so the script tag cannot close or
/// break out of an HTML comment or script string.
pub fn json_ld(out: &mut String, s: &str) {
    out.push_str(
        &s.replace("</", "<\\/").replace("<!--", "\\u003c!--").replace("-->", "--\\u003e").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029"),
    );
}

/// Append a plain string as a quoted, escaped JSON string safe inside `<script type="application/ld+json">`.
pub fn json_str_into(out: &mut String, s: &str) {
    let mut quoted = String::with_capacity(s.len() + 2);
    crate::json::str_into(&mut quoted, s);
    json_ld(out, &quoted);
}

/// Append a whole number in decimal, without allocating.
#[inline]
pub fn int_into(out: &mut String, n: i64) {
    let mut digits = [0u8; 21];
    let mut at = digits.len();
    let mut left = n.unsigned_abs();
    loop {
        at -= 1;
        digits[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    if n < 0 {
        at -= 1;
        digits[at] = b'-';
    }
    if let Ok(t) = std::str::from_utf8(&digits[at..]) {
        out.push_str(t);
    }
}

/// Append a finite floating-point number for HTML display.
#[inline]
pub fn float_into(out: &mut String, f: f64) {
    use std::fmt::Write;
    if f.is_finite() {
        let v = if f == 0.0 { 0.0 } else { f };
        let _ = write!(out, "{v}");
    }
}

/// Append the 4-digit UTC year of a Unix millisecond timestamp (e.g. `2026`).
#[inline]
pub fn year_into(out: &mut String, ms: i64) {
    int_into(out, crate::time::Date::from_ms(ms).year());
}

/// Parse an RFC 4122 UUID (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`) into canonical lowercase.
pub fn parse_uuid(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() != 36 {
        return None;
    }
    for (i, &c) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != b'-' {
                return None;
            }
        } else if !c.is_ascii_hexdigit() {
            return None;
        }
    }
    Some(s.to_ascii_lowercase())
}

/// Percent-encode text for use inside a URL path or query value.
pub fn url(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    url_into(&mut out, s);
    out
}

/// Alias of [`url`] for script bodies (`url_encode("a b") == "a%20b"`).
pub fn url_encode(s: &str) -> String {
    url(s)
}

/// Percent-decode a URL component (`+` stays `+`; `%XX` decoded strictly as UTF-8).
pub fn url_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Encode bytes as standard Base64 with `=` padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    crate::files::base64_encode(bytes)
}

/// Decode standard or URL-safe Base64 (with or without `=` padding). Returns `None` on invalid input.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Some(Vec::new());
    }
    let trimmed = clean.strip_suffix(b"==").or_else(|| clean.strip_suffix(b"=")).unwrap_or(&clean);
    if trimmed.len() % 4 == 1 {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    let mut i = 0;
    while i + 4 <= trimmed.len() {
        let a = val(trimmed[i])?;
        let b = val(trimmed[i + 1])?;
        let c = val(trimmed[i + 2])?;
        let d = val(trimmed[i + 3])?;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push((n >> 16) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
        i += 4;
    }
    match trimmed.len() - i {
        0 => {}
        2 => {
            let a = val(trimmed[i])?;
            let b = val(trimmed[i + 1])?;
            let n = (a << 18) | (b << 12);
            out.push((n >> 16) as u8);
        }
        3 => {
            let a = val(trimmed[i])?;
            let b = val(trimmed[i + 1])?;
            let c = val(trimmed[i + 2])?;
            let n = (a << 18) | (b << 12) | (c << 6);
            out.push((n >> 16) as u8);
            out.push(((n >> 8) & 0xff) as u8);
        }
        _ => return None,
    }
    Some(out)
}

/// Zero-dependency parsed HTTP/HTTPS URL for script bodies (`Url::parse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query: String,
}

impl Url {
    /// Parse an `http://` or `https://` URL. Returns `None` for malformed or non-HTTP URLs.
    pub fn parse(raw: &str) -> Option<Url> {
        let trimmed = raw.trim();
        let (scheme, rest) = trimmed.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let no_frag = rest.split('#').next().unwrap_or(rest);
        let (authority, tail) = match no_frag.find(['/', '?']) {
            Some(i) => (&no_frag[..i], &no_frag[i..]),
            None => (no_frag, ""),
        };
        if authority.is_empty() || authority.contains('@') || authority.bytes().any(|b| b <= b' ' || b >= 0x7f) {
            return None;
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                let port: u16 = p.parse().ok().filter(|n| *n > 0)?;
                (h.to_ascii_lowercase(), Some(port))
            }
            _ => (authority.to_ascii_lowercase(), None),
        };
        if host.is_empty() {
            return None;
        }
        let (path_raw, query) = match tail.split_once('?') {
            Some((p, q)) => (p, q.to_string()),
            None => (tail, String::new()),
        };
        let path = if path_raw.is_empty() { "/".to_string() } else { normalize_url_path(path_raw) };
        Some(Url { scheme, host, port, path, query })
    }
    /// Scheme + host + non-default port (`https://example.com` or `http://127.0.0.1:8080`).
    pub fn origin(&self) -> String {
        let default_port = if self.scheme == "https" { 443 } else { 80 };
        match self.port {
            Some(p) if p != default_port => format!("{}://{}:{p}", self.scheme, self.host),
            _ => format!("{}://{}", self.scheme, self.host),
        }
    }
    /// Full normalized URL string (without fragment).
    pub fn as_string(&self) -> String {
        if self.query.is_empty() { format!("{}{}", self.origin(), self.path) } else { format!("{}{}?{}", self.origin(), self.path, self.query) }
    }
    /// Resolve a relative or absolute reference against this URL.
    pub fn resolve(&self, reference: &str) -> Option<Url> {
        let r = reference.trim();
        if r.is_empty() {
            return Some(self.clone());
        }
        if r.starts_with("http://") || r.starts_with("https://") {
            return Url::parse(r);
        }
        if let Some(after) = r.strip_prefix("//") {
            return Url::parse(&format!("{}://{after}", self.scheme));
        }
        if r.starts_with('/') {
            return Url::parse(&format!("{}{r}", self.origin()));
        }
        if r.starts_with('?') {
            return Url::parse(&format!("{}{}{r}", self.origin(), self.path));
        }
        let dir = match self.path.rfind('/') {
            Some(i) => &self.path[..=i],
            None => "/",
        };
        Url::parse(&format!("{}{dir}{r}", self.origin()))
    }
    /// Read the first decoded query parameter matching `key`.
    pub fn query_param(&self, key: &str) -> Option<String> {
        for pair in self.query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            if url_decode(k).as_deref() == Some(key) {
                return url_decode(&v.replace('+', " "));
            }
        }
        None
    }
}

/// Collapse `.` and `..` segments in a URL path (RFC 3986 section 5.2.4).
fn normalize_url_path(raw: &str) -> String {
    if !raw.contains("/.") && !raw.ends_with("/.") && !raw.ends_with("/..") {
        return raw.to_string();
    }
    let trailing_slash = raw.ends_with('/') || raw.ends_with("/.") || raw.ends_with("/..");
    let mut segs: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    let mut out = String::from("/");
    out.push_str(&segs.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    out
}

/// Append percent-encoded text for use inside a URL path or query value, without extra allocations.
pub fn url_into(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut from = 0;
    for (i, b) in s.bytes().enumerate() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            continue;
        }
        if i > from {
            out.push_str(&s[from..i]);
        }
        let enc = [b'%', HEX[(b >> 4) as usize], HEX[(b & 0xf) as usize]];
        if let Ok(t) = std::str::from_utf8(&enc) {
            out.push_str(t);
        }
        from = i + 1;
    }
    if from < s.len() {
        out.push_str(&s[from..]);
    }
}

fn push_grouped_uint(out: &mut String, mut whole: u64, sep: &str) {
    let mut rev_digits = [0u8; 24];
    let mut len = 0usize;
    loop {
        rev_digits[len] = b'0' + (whole % 10) as u8;
        len += 1;
        whole /= 10;
        if whole == 0 {
            break;
        }
    }
    for i in (0..len).rev() {
        out.push(rev_digits[i] as char);
        if i > 0 && i.is_multiple_of(3) && !sep.is_empty() {
            out.push_str(sep);
        }
    }
}

/// Append a whole number formatted with the active `[locale]` thousands separator (`12,345` or `12.345`).
pub fn number_into(out: &mut String, n: i64) {
    if n < 0 {
        out.push('-');
    }
    let abs = n.unsigned_abs();
    active_locale(|loc| {
        let sep = loc.map_or(",", |l| l.thousands.as_str());
        push_grouped_uint(out, abs, sep);
    });
}

/// Append a finite floating-point number formatted with the active `[locale]` separators.
pub fn float_locale_into(out: &mut String, f: f64) {
    if !f.is_finite() {
        return;
    }
    let v = if f == 0.0 { 0.0 } else { f };
    let raw = format!("{v}");
    active_locale(|loc| {
        let Some(l) = loc else {
            out.push_str(&raw);
            return;
        };
        let (neg, rest) = match raw.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, raw.as_str()),
        };
        if neg {
            out.push('-');
        }
        match rest.split_once('.') {
            Some((whole, frac)) if whole.bytes().all(|b| b.is_ascii_digit()) => {
                if let Ok(n) = whole.parse::<u64>() {
                    push_grouped_uint(out, n, &l.thousands);
                } else {
                    out.push_str(whole);
                }
                out.push_str(&l.decimal);
                out.push_str(frac);
            }
            _ => {
                if let Ok(n) = rest.parse::<u64>() {
                    push_grouped_uint(out, n, &l.thousands);
                } else {
                    out.push_str(rest);
                }
            }
        }
    });
}

/// Integer cents as `1,234.50` (or using active `[locale]` settings).
pub fn money(cents: i64) -> String {
    let mut s = String::with_capacity(16);
    money_into(&mut s, cents);
    s
}

/// Append integer cents as `1,234.50` (or using active `[locale]` settings).
#[inline]
pub fn money_into(out: &mut String, cents: i64) {
    active_locale(|loc| {
        let c = cents.unsigned_abs();
        let Some(l) = loc else {
            let mut buf = [0u8; 32];
            let mut at = buf.len();
            at -= 1;
            buf[at] = b'0' + (c % 10) as u8;
            at -= 1;
            buf[at] = b'0' + (c % 100 / 10) as u8;
            at -= 1;
            buf[at] = b'.';
            let mut whole = c / 100;
            let mut count = 0usize;
            loop {
                if count > 0 && count.is_multiple_of(3) {
                    at -= 1;
                    buf[at] = b',';
                }
                at -= 1;
                buf[at] = b'0' + (whole % 10) as u8;
                whole /= 10;
                count += 1;
                if whole == 0 {
                    break;
                }
            }
            if cents < 0 {
                at -= 1;
                buf[at] = b'-';
            }
            if let Ok(t) = std::str::from_utf8(&buf[at..]) {
                out.push_str(t);
            }
            return;
        };
        if cents < 0 {
            out.push('-');
        }
        out.push_str(&l.currency_prefix);
        push_grouped_uint(out, c / 100, &l.thousands);
        out.push_str(&l.decimal);
        out.push((b'0' + (c % 100 / 10) as u8) as char);
        out.push((b'0' + (c % 10) as u8) as char);
        out.push_str(&l.currency_suffix);
    });
}

/// Format calendar `(year, month, day)` using the active `[locale]` `date_format` (`yyyy-MM-dd` by default).
pub fn date_ymd_into(out: &mut String, y: i64, m: u8, d: u8) {
    active_locale(|loc| {
        let pat = loc.map_or("yyyy-MM-dd", |l| l.date_format.as_str());
        if (0..=9999).contains(&y) {
            let y = y as u32;
            let y4 = [b'0' + (y / 1000) as u8, b'0' + ((y / 100) % 10) as u8, b'0' + ((y / 10) % 10) as u8, b'0' + (y % 10) as u8];
            let m2 = [b'0' + m / 10, b'0' + m % 10];
            let d2 = [b'0' + d / 10, b'0' + d % 10];
            let buf = match pat {
                "dd/MM/yyyy" => [d2[0], d2[1], b'/', m2[0], m2[1], b'/', y4[0], y4[1], y4[2], y4[3]],
                "dd.MM.yyyy" => [d2[0], d2[1], b'.', m2[0], m2[1], b'.', y4[0], y4[1], y4[2], y4[3]],
                "dd-MM-yyyy" => [d2[0], d2[1], b'-', m2[0], m2[1], b'-', y4[0], y4[1], y4[2], y4[3]],
                "MM/dd/yyyy" => [m2[0], m2[1], b'/', d2[0], d2[1], b'/', y4[0], y4[1], y4[2], y4[3]],
                _ => [y4[0], y4[1], y4[2], y4[3], b'-', m2[0], m2[1], b'-', d2[0], d2[1]],
            };
            if let Ok(t) = std::str::from_utf8(&buf) {
                out.push_str(t);
            }
        } else {
            use std::fmt::Write;
            let _ = match pat {
                "dd/MM/yyyy" => write!(out, "{d:02}/{m:02}/{y:04}"),
                "dd.MM.yyyy" => write!(out, "{d:02}.{m:02}.{y:04}"),
                "dd-MM-yyyy" => write!(out, "{d:02}-{m:02}-{y:04}"),
                "MM/dd/yyyy" => write!(out, "{m:02}/{d:02}/{y:04}"),
                _ => write!(out, "{y:04}-{m:02}-{d:02}"),
            };
        }
    });
}

fn shift_ms(ms: i64) -> i64 {
    active_locale(|loc| {
        let Some(tz) = loc.and_then(|l| l.time_zone.as_deref()) else {
            return ms;
        };
        let off = crate::time::tz_offset_mins(tz, ms).unwrap_or(0);
        ms.saturating_add(off * 60_000)
    })
}

/// Unix milliseconds as `YYYY-MM-DD` (UTC, or active `[locale]` time zone and date format).
pub fn date(ms: i64) -> String {
    let mut out = String::with_capacity(10);
    date_into(&mut out, ms);
    out
}

/// Append Unix milliseconds as `YYYY-MM-DD` (UTC, or active `[locale]` time zone and date format).
pub fn date_into(out: &mut String, ms: i64) {
    let ms = shift_ms(ms);
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    date_ymd_into(out, y, m, d);
}

/// Unix milliseconds as `YYYY-MM-DD HH:MM` (UTC, or active `[locale]` time zone and date format).
pub fn datetime(ms: i64) -> String {
    let mut out = String::with_capacity(16);
    datetime_into(&mut out, ms);
    out
}

/// Append Unix milliseconds as `YYYY-MM-DD HH:MM` (UTC, or active `[locale]` time zone and date format).
pub fn datetime_into(out: &mut String, ms: i64) {
    let shifted = shift_ms(ms);
    let days = shifted.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    date_ymd_into(out, y, m, d);
    let secs = shifted.div_euclid(1000).rem_euclid(86_400);
    let h = (secs / 3600) as u8;
    let min = ((secs % 3600) / 60) as u8;
    let buf = [b' ', b'0' + h / 10, b'0' + h % 10, b':', b'0' + min / 10, b'0' + min % 10];
    if let Ok(t) = std::str::from_utf8(&buf) {
        out.push_str(t);
    }
}

/// Render a safe, XSS-free Markdown subset to HTML (headings, paragraphs, lists, blockquotes,
/// horizontal rules, fenced code blocks, GFM pipe tables, inline code, emphasis, strikethrough,
/// and links restricted to `https://`, `http://`, `mailto:`, `/…`, and `#…`).
/// Raw HTML is never passed through — all text is HTML-escaped.
pub fn markdown_into(out: &mut String, src: &str) {
    let lines: Vec<&str> = src.lines().collect();
    let mut room = MdRoom { looks: 8 * src.len() + (4 << 20), cells: src.len() + 10_000 };
    md_blocks(out, &lines, 0, &mut room);
}

/// What one text may still cost beyond its own length. Neither bound is met by a text
/// anyone wrote; without them, a megabyte of `[` held a thread for minutes, and a table
/// with a wide head over many empty rows became a page of terabytes.
struct MdRoom {
    /// Bytes that searches for the end of a mark may still read in vain. Each search reads
    /// to the end of its line when there is none. With nothing left, a mark is plain text.
    looks: usize,
    /// Empty cells that may still be added to rows shorter than their table's head.
    cells: usize,
}

fn md_blocks(out: &mut String, lines: &[&str], depth: usize, room: &mut MdRoom) {
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // Fenced code block (``` or ~~~)
        if let Some((fence_ch, fence_len, lang)) = md_fence_open(trimmed) {
            out.push_str("<pre><code");
            if !lang.is_empty() && lang.len() <= 32 && lang.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'#')) {
                out.push_str(" class=\"language-");
                esc(out, lang);
                out.push('"');
            }
            out.push('>');
            i += 1;
            while i < lines.len() {
                if md_fence_close(lines[i].trim(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                esc(out, lines[i]);
                out.push('\n');
                i += 1;
            }
            out.push_str("</code></pre>\n");
            continue;
        }
        // ATX Heading (# .. ######)
        if let Some((level, content)) = md_heading(trimmed) {
            out.push_str("<h");
            out.push((b'0' + level) as char);
            out.push('>');
            md_inline(out, content, false, 0, room);
            out.push_str("</h");
            out.push((b'0' + level) as char);
            out.push_str(">\n");
            i += 1;
            continue;
        }
        // Horizontal rule (---, ***, ___)
        if md_hr(trimmed) {
            out.push_str("<hr>\n");
            i += 1;
            continue;
        }
        // Blockquote (> ...)
        if md_quote_strip(line).is_some() {
            let mut inner = Vec::new();
            while i < lines.len() {
                if let Some(rest) = md_quote_strip(lines[i]) {
                    inner.push(rest);
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("<blockquote>\n");
            if depth < 8 {
                md_blocks(out, &inner, depth + 1, room);
            } else {
                out.push_str("<p>");
                for (k, l) in inner.iter().enumerate() {
                    if k > 0 {
                        out.push('\n');
                    }
                    esc(out, l);
                }
                out.push_str("</p>\n");
            }
            out.push_str("</blockquote>\n");
            continue;
        }
        // GFM pipe table (header + separator row)
        if line.contains('|')
            && i + 1 < lines.len()
            && let Some(aligns) = md_table_sep(lines[i + 1])
        {
            let headers = md_table_cells(line);
            out.push_str("<table>\n<thead><tr>");
            for (c, cell) in headers.iter().enumerate() {
                out.push_str("<th");
                if let Some(Some(al)) = aligns.get(c) {
                    out.push_str(" align=\"");
                    out.push_str(al);
                    out.push('"');
                }
                out.push('>');
                md_inline(out, cell, false, 0, room);
                out.push_str("</th>");
            }
            out.push_str("</tr></thead>\n");
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let r = lines[i];
                let rt = r.trim();
                if rt.is_empty() || !r.contains('|') || md_fence_open(rt).is_some() || md_heading(rt).is_some() {
                    break;
                }
                rows.push(md_table_cells(r));
                i += 1;
            }
            if !rows.is_empty() {
                out.push_str("<tbody>\n");
                let ncols = headers.len().max(aligns.len());
                for row in rows {
                    out.push_str("<tr>");
                    let short = ncols.saturating_sub(row.len());
                    let filled = short.min(room.cells);
                    room.cells -= filled;
                    for c in 0..ncols - (short - filled) {
                        out.push_str("<td");
                        if let Some(Some(al)) = aligns.get(c) {
                            out.push_str(" align=\"");
                            out.push_str(al);
                            out.push('"');
                        }
                        out.push('>');
                        if let Some(cell) = row.get(c) {
                            md_inline(out, cell, false, 0, room);
                        }
                        out.push_str("</td>");
                    }
                    out.push_str("</tr>\n");
                }
                out.push_str("</tbody>\n");
            }
            out.push_str("</table>\n");
            continue;
        }
        // Unordered or ordered list
        if let Some((ordered, indent, first_text)) = md_list_item(line) {
            let tag = if ordered { "ol" } else { "ul" };
            out.push('<');
            out.push_str(tag);
            out.push_str(">\n");
            let mut first = Some(first_text);
            while i < lines.len() {
                let item_text = if let Some(t) = first.take() {
                    i += 1;
                    t
                } else if let Some((ord2, ind2, t)) = md_list_item(lines[i])
                    && ord2 == ordered
                    && ind2 == indent
                {
                    i += 1;
                    t
                } else {
                    break;
                };
                // Collect indented sub-lines (nested list or wrapped continuation).
                let mut sub: Vec<&str> = Vec::new();
                while i < lines.len() {
                    let next = lines[i];
                    if next.trim().is_empty() {
                        break;
                    }
                    let next_indent = next.bytes().take_while(|&b| b == b' ').count();
                    if next_indent >= indent + 2 {
                        sub.push(&next[indent + 2..]);
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.push_str("<li>");
                md_inline(out, item_text, false, 0, room);
                if !sub.is_empty() && depth < 8 {
                    if sub.first().is_some_and(|s| md_list_item(s).is_some()) {
                        out.push('\n');
                        md_blocks(out, &sub, depth + 1, room);
                    } else {
                        for cont in &sub {
                            out.push('\n');
                            md_inline(out, cont.trim(), false, 0, room);
                        }
                    }
                }
                out.push_str("</li>\n");
            }
            out.push_str("</");
            out.push_str(tag);
            out.push_str(">\n");
            continue;
        }
        // Paragraph: consecutive plain lines until blank or block starter.
        out.push_str("<p>");
        let mut p_idx = 0;
        while i < lines.len() {
            let cur = lines[i];
            let ct = cur.trim();
            if ct.is_empty() {
                break;
            }
            if p_idx > 0
                && (md_fence_open(ct).is_some()
                    || md_heading(ct).is_some()
                    || md_hr(ct)
                    || md_quote_strip(cur).is_some()
                    || md_list_item(cur).is_some()
                    || (cur.contains('|') && i + 1 < lines.len() && md_table_sep(lines[i + 1]).is_some()))
            {
                break;
            }
            if p_idx > 0 {
                if lines[i - 1].ends_with("  ") {
                    out.push_str("<br>\n");
                } else {
                    out.push('\n');
                }
            }
            md_inline(out, cur.trim_end(), false, 0, room);
            p_idx += 1;
            i += 1;
        }
        out.push_str("</p>\n");
    }
}

fn md_fence_open(trimmed: &str) -> Option<(u8, usize, &str)> {
    let b = trimmed.as_bytes();
    let ch = *b.first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = b.iter().take_while(|&&c| c == ch).count();
    if len < 3 {
        return None;
    }
    let rest = trimmed[len..].trim();
    if ch == b'`' && rest.contains('`') {
        return None;
    }
    let lang = rest.split_whitespace().next().unwrap_or("");
    Some((ch, len, lang))
}

fn md_fence_close(trimmed: &str, ch: u8, min_len: usize) -> bool {
    let b = trimmed.as_bytes();
    let len = b.iter().take_while(|&&c| c == ch).count();
    len >= min_len && trimmed[len..].trim().is_empty()
}

fn md_heading(trimmed: &str) -> Option<(u8, &str)> {
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let mut text = rest.trim();
    let stripped = text.trim_end_matches('#');
    if stripped.len() < text.len() && (stripped.is_empty() || stripped.ends_with(' ') || stripped.ends_with('\t')) {
        text = stripped.trim_end();
    }
    Some((level as u8, text))
}

fn md_hr(trimmed: &str) -> bool {
    let mut ch = 0u8;
    let mut count = 0usize;
    for b in trimmed.bytes() {
        if b == b' ' || b == b'\t' {
            continue;
        }
        if matches!(b, b'-' | b'*' | b'_') {
            if ch == 0 {
                ch = b;
            } else if ch != b {
                return false;
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn md_quote_strip(line: &str) -> Option<&str> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return None;
    }
    let rest = line[spaces..].strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn md_list_item(line: &str) -> Option<(bool, usize, &str)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    let rest = &line[indent..];
    let b = rest.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'-' | b'*' | b'+') && (b[1] == b' ' || b[1] == b'\t') {
        return Some((false, indent, rest[2..].trim_start()));
    }
    let digits = b.iter().take_while(|&&c| c.is_ascii_digit()).count();
    if (1..=9).contains(&digits) && b.get(digits) == Some(&b'.') && matches!(b.get(digits + 1), Some(b' ' | b'\t')) {
        return Some((true, indent, rest[digits + 2..].trim_start()));
    }
    None
}

fn md_table_cells(line: &str) -> Vec<String> {
    let mut t = line.trim();
    if let Some(r) = t.strip_prefix('|') {
        t = r;
    }
    if t.ends_with('|') && !t.ends_with("\\|") {
        t = &t[..t.len() - 1];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    let mut in_code = false;
    while let Some(c) = chars.next() {
        if c == '\\' && !in_code && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
            continue;
        }
        if c == '`' {
            in_code = !in_code;
            cur.push(c);
            continue;
        }
        if c == '|' && !in_code {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    out.push(cur.trim().to_string());
    out
}

fn md_table_sep(line: &str) -> Option<Vec<Option<&'static str>>> {
    if !line.contains('|') || !line.contains('-') {
        return None;
    }
    let cells = md_table_cells(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in &cells {
        let c = cell.trim();
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let mid = c.trim_start_matches(':').trim_end_matches(':');
        if mid.is_empty() || !mid.bytes().all(|b| b == b'-') {
            return None;
        }
        let al = match (left, right) {
            (true, true) => Some("center"),
            (true, false) => Some("left"),
            (false, true) => Some("right"),
            (false, false) => None,
        };
        aligns.push(al);
    }
    Some(aligns)
}

/// Safe URL allowlist for Markdown links: `https://`, `http://`, `mailto:`, single-slash `/…`,
/// or `#…`. Rejects control chars, whitespace, `javascript:`, `data:`, `vbscript:`, `//…`, `/\…`.
fn md_safe_href(raw: &str) -> Option<(&str, bool)> {
    let mut s = raw.trim();
    if let Some(inner) = s.strip_prefix('<').and_then(|x| x.strip_suffix('>')) {
        s = inner.trim();
    }
    if s.is_empty() || !s.bytes().all(|b| b > 0x20 && b != 0x7f) {
        return None;
    }
    let low = s.to_ascii_lowercase();
    if (low.starts_with("https://") && s.len() > 8) || (low.starts_with("http://") && s.len() > 7) {
        return Some((s, true));
    }
    if low.starts_with("mailto:") && s.len() > 7 {
        return Some((s, false));
    }
    if s.starts_with('#') && s.len() > 1 {
        return Some((s, false));
    }
    if s.starts_with('/') && !s.starts_with("//") && !s.starts_with("/\\") {
        return Some((s, false));
    }
    None
}

fn md_is_ascii_punct(b: u8) -> bool {
    matches!(
        b,
        b'\\'
            | b'`'
            | b'*'
            | b'_'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b'('
            | b')'
            | b'#'
            | b'+'
            | b'-'
            | b'.'
            | b'!'
            | b'|'
            | b'~'
            | b'<'
            | b'>'
            | b'&'
            | b'"'
            | b'\''
    )
}

fn md_find_close_double(b: &[u8], start: usize, ch: u8, room: &mut MdRoom) -> Option<usize> {
    if room.looks == 0 {
        return None;
    }
    let mut i = start;
    while i + 1 < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&c| c == b'`').count();
            i += run;
            while i < b.len() {
                if b[i] == b'`' {
                    let r2 = b[i..].iter().take_while(|&&c| c == b'`').count();
                    i += r2;
                    if r2 == run {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b[i] == ch && b[i + 1] == ch {
            let after_ok = ch != b'_' || !b.get(i + 2).is_some_and(u8::is_ascii_alphanumeric);
            if i > start && !b[start].is_ascii_whitespace() && !b[i - 1].is_ascii_whitespace() && after_ok {
                return Some(i);
            }
        }
        i += 1;
    }
    room.looks = room.looks.saturating_sub(i - start);
    None
}

fn md_find_close_single(b: &[u8], start: usize, ch: u8, room: &mut MdRoom) -> Option<usize> {
    if room.looks == 0 {
        return None;
    }
    let mut i = start;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&c| c == b'`').count();
            i += run;
            while i < b.len() {
                if b[i] == b'`' {
                    let r2 = b[i..].iter().take_while(|&&c| c == b'`').count();
                    i += r2;
                    if r2 == run {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b[i] == ch {
            if b.get(i + 1) == Some(&ch) {
                i += 2;
                continue;
            }
            let after_ok = ch != b'_' || !b.get(i + 1).is_some_and(u8::is_ascii_alphanumeric);
            if i > start && !b[start].is_ascii_whitespace() && !b[i - 1].is_ascii_whitespace() && after_ok {
                return Some(i);
            }
        }
        i += 1;
    }
    room.looks = room.looks.saturating_sub(i - start);
    None
}

fn md_find_link<'a>(s: &'a str, start: usize, room: &mut MdRoom) -> Option<(&'a str, &'a str, usize)> {
    if room.looks == 0 {
        return None;
    }
    let b = s.as_bytes();
    let mut i = start + 1;
    let mut bracket_depth = 1usize;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|&&c| c == b'`').count();
            i += run;
            while i < b.len() {
                if b[i] == b'`' {
                    let r2 = b[i..].iter().take_while(|&&c| c == b'`').count();
                    i += r2;
                    if r2 == run {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b[i] == b'[' {
            bracket_depth += 1;
        } else if b[i] == b']' {
            bracket_depth -= 1;
            if bracket_depth == 0 {
                break;
            }
        }
        i += 1;
    }
    if bracket_depth != 0 || b.get(i + 1) != Some(&b'(') {
        room.looks = room.looks.saturating_sub(i - start);
        return None;
    }
    let label = &s[start + 1..i];
    let href_start = i + 2;
    let mut j = href_start;
    let mut paren_depth = 1usize;
    while j < b.len() {
        if b[j] == b'\\' && j + 1 < b.len() {
            j += 2;
            continue;
        }
        if b[j] == b'(' {
            paren_depth += 1;
        } else if b[j] == b')' {
            paren_depth -= 1;
            if paren_depth == 0 {
                let href = &s[href_start..j];
                return Some((label, href, j + 1));
            }
        }
        j += 1;
    }
    room.looks = room.looks.saturating_sub(j - start);
    None
}

fn md_inline(out: &mut String, s: &str, in_link: bool, depth: usize, room: &mut MdRoom) {
    if depth >= 8 {
        esc(out, s);
        return;
    }
    let b = s.as_bytes();
    let mut i = 0;
    let mut plain = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if i + 1 < b.len() && md_is_ascii_punct(b[i + 1]) => {
                esc(out, &s[plain..i]);
                esc(out, &s[i + 1..i + 2]);
                i += 2;
                plain = i;
            }
            b'`' => {
                let run = b[i..].iter().take_while(|&&c| c == b'`').count();
                let content_start = i + run;
                let mut j = content_start;
                let mut found = None;
                while j < b.len() && room.looks > 0 {
                    if b[j] == b'`' {
                        let r2 = b[j..].iter().take_while(|&&c| c == b'`').count();
                        if r2 == run {
                            found = Some(j);
                            break;
                        }
                        j += r2;
                    } else {
                        j += 1;
                    }
                }
                if let Some(end) = found {
                    esc(out, &s[plain..i]);
                    let mut inner = &s[content_start..end];
                    if inner.len() >= 2 && inner.starts_with(' ') && inner.ends_with(' ') && inner.bytes().any(|c| c != b' ') {
                        inner = &inner[1..inner.len() - 1];
                    }
                    out.push_str("<code>");
                    esc(out, inner);
                    out.push_str("</code>");
                    i = end + run;
                    plain = i;
                } else {
                    room.looks = room.looks.saturating_sub(j - content_start);
                    i += run;
                }
            }
            b'[' if !in_link => {
                if let Some((label, href, next_i)) = md_find_link(s, i, room) {
                    esc(out, &s[plain..i]);
                    if let Some((clean_href, external)) = md_safe_href(href) {
                        out.push_str("<a href=\"");
                        esc(out, clean_href);
                        out.push('"');
                        if external {
                            out.push_str(" rel=\"noopener noreferrer\"");
                        }
                        out.push('>');
                        md_inline(out, label, true, depth + 1, room);
                        out.push_str("</a>");
                    } else {
                        md_inline(out, label, true, depth + 1, room);
                    }
                    i = next_i;
                    plain = i;
                } else {
                    i += 1;
                }
            }
            b'*' | b'_' => {
                let ch = b[i];
                let prev_alnum = ch == b'_' && i > 0 && b[i - 1].is_ascii_alphanumeric();
                if !prev_alnum && i + 1 < b.len() && b[i + 1] == ch {
                    if let Some(end) = md_find_close_double(b, i + 2, ch, room) {
                        esc(out, &s[plain..i]);
                        out.push_str("<strong>");
                        md_inline(out, &s[i + 2..end], in_link, depth + 1, room);
                        out.push_str("</strong>");
                        i = end + 2;
                        plain = i;
                        continue;
                    }
                } else if !prev_alnum && let Some(end) = md_find_close_single(b, i + 1, ch, room) {
                    esc(out, &s[plain..i]);
                    out.push_str("<em>");
                    md_inline(out, &s[i + 1..end], in_link, depth + 1, room);
                    out.push_str("</em>");
                    i = end + 1;
                    plain = i;
                    continue;
                }
                i += 1;
            }
            b'~' if i + 1 < b.len() && b[i + 1] == b'~' => {
                if let Some(end) = md_find_close_double(b, i + 2, b'~', room) {
                    esc(out, &s[plain..i]);
                    out.push_str("<del>");
                    md_inline(out, &s[i + 2..end], in_link, depth + 1, room);
                    out.push_str("</del>");
                    i = end + 2;
                    plain = i;
                } else {
                    i += 2;
                }
            }
            _ => i += 1,
        }
    }
    if plain < s.len() {
        esc(out, &s[plain..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The escapers as anyone would write them who does not care about speed: one character
    /// at a time. What the fast ones answer has to be the same, for every byte at every place.
    fn slow_html(s: &str) -> String {
        s.chars()
            .map(|c| match c {
                '&' => "&amp;".to_string(),
                '<' => "&lt;".to_string(),
                '>' => "&gt;".to_string(),
                '"' => "&quot;".to_string(),
                '\'' => "&#39;".to_string(),
                c => c.to_string(),
            })
            .collect()
    }
    fn slow_json(s: &str) -> String {
        let inner: String = s
            .chars()
            .map(|c| match c {
                '"' => "\\\"".to_string(),
                '\\' => "\\\\".to_string(),
                '\n' => "\\n".to_string(),
                '\r' => "\\r".to_string(),
                '\t' => "\\t".to_string(),
                c if (c as u32) < 0x20 => format!("\\u{:04x}", c as u32),
                c => c.to_string(),
            })
            .collect();
        format!("\"{inner}\"")
    }
    fn held(s: &str) {
        let (mut html, mut json, mut script) = (String::new(), String::new(), String::new());
        esc(&mut html, s);
        crate::json::str_into(&mut json, s);
        json_str_into(&mut script, s);
        assert_eq!(html, slow_html(s), "{s:?}");
        assert_eq!(json, slow_json(s), "{s:?}");
        // What breaks out of an element, of a quoted attribute, of a JSON string, of a script.
        assert!(!html.contains(['<', '>', '"', '\'']), "{s:?}: {html}");
        assert!(!json.bytes().any(|b| b < 0x20), "{s:?}: {json}");
        for end in ["</", "<!--", "-->", "\u{2028}", "\u{2029}"] {
            assert!(!script.contains(end), "{s:?}: {script}");
        }
        // And nothing is lost: a reader of JSON gets the text back from both.
        for text in [&json, &script] {
            assert_eq!(crate::json::parse(text).ok().as_ref().and_then(crate::json::Json::as_str), Some(s), "{text}");
        }
    }

    /// The escapers test sixteen bytes at a time and finish the rest one by one: the place
    /// where the two meet is where a byte gets lost. Every character that means something to
    /// HTML, JSON or a script, every control character, and characters of two, three and four
    /// bytes, at every place of texts of 0 to 64 bytes, beginning at every address.
    #[test]
    fn no_character_gets_past_an_escaper_at_any_place_of_any_length() {
        let mut marks: Vec<String> = (0u8..0x20).map(|b| (b as char).to_string()).collect();
        marks.extend(["<", ">", "&", "\"", "'", "/", "\\", "\u{7f}", "\u{80}", "\u{2028}", "\u{2029}", "é", "☃", "😀", "</", "<!--", "-->"].map(String::from));
        held("");
        for len in 0..=64usize {
            // Filled with a letter, and with characters whose bytes straddle the blocks.
            for fill in ["a", "é", "☃", "😀"] {
                let fill = fill.repeat(len / fill.len() + 1);
                for mark in &marks {
                    for at in (0..=len).filter(|at| fill.is_char_boundary(*at)) {
                        let tail = (0..=len - at).rev().find(|n| fill.is_char_boundary(*n)).unwrap_or(0);
                        held(&format!("{}{mark}{}", &fill[..at], &fill[..tail]));
                    }
                }
            }
        }
        // The same text at each of sixteen addresses, and only marks.
        let text = "x<\u{1}é\"☃\\'😀&\u{2028}y>".repeat(6);
        for skip in 0..16 {
            let moved = format!("{}{text}", "z".repeat(skip));
            held(&moved[skip..]);
        }
        for mark in &marks {
            for n in 1..=40 {
                held(&mark.repeat(n));
            }
        }
    }
    #[test]
    fn html_escapes_across_block_boundaries() {
        for n in 0..48 {
            let prefix = format!("{}💧", "a".repeat(n));
            for (special, escaped) in [('&', "&amp;"), ('<', "&lt;"), ('>', "&gt;"), ('"', "&quot;"), ('\'', "&#39;")] {
                let mut out = String::new();
                esc(&mut out, &format!("{prefix}{special}more ordinary text"));
                assert_eq!(out, format!("{prefix}{escaped}more ordinary text"));
            }
        }
    }

    #[test]
    fn formats() {
        assert_eq!(money(123_450), "1,234.50");
        assert_eq!(money(-5), "-0.05");
        for (cents, text) in [
            (0, "0.00"),
            (7, "0.07"),
            (99_999, "999.99"),
            (100_000, "1,000.00"),
            (-123_456_789, "-1,234,567.89"),
            (i64::MAX, "92,233,720,368,547,758.07"),
            (i64::MIN, "-92,233,720,368,547,758.08"),
        ] {
            assert_eq!(money(cents), text);
        }
        for n in [0, 5, -5, 10, 1_790_000_001_000, i64::MAX, i64::MIN] {
            let mut s = String::from("n=");
            int_into(&mut s, n);
            assert_eq!(s, format!("n={n}"));
        }
        assert_eq!(url("a b/é?"), "a%20b%2F%C3%A9%3F");
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_796_256_000_000), "2026-12-03");
        assert_eq!(datetime(1_796_256_000_000 + 3_660_000), "2026-12-03 01:01");
        let mut s = String::new();
        esc(&mut s, "<a href=\"x\">&'");
        assert_eq!(s, "&lt;a href=&quot;x&quot;&gt;&amp;&#39;");
        // Text around and between the escaped characters is kept, whatever its width in bytes.
        let mut s = String::new();
        esc(&mut s, "é<ü>日本&x");
        assert_eq!(s, "é&lt;ü&gt;日本&amp;x");
        let mut s = String::from("kept ");
        esc(&mut s, "");
        esc(&mut s, "plain");
        assert_eq!(s, "kept plain");

        let mut ld = String::new();
        json_ld(&mut ld, "{\"html\":\"</script><!--comment-->\u{2028}\u{2029}\"}");
        assert!(!ld.contains("</") && !ld.contains("<!--") && !ld.contains("-->") && !ld.contains('\u{2028}') && !ld.contains('\u{2029}'), "{ld}");
        let parsed = crate::json::parse(&ld).expect("json_ld output must remain valid JSON");
        assert_eq!(parsed.get("html").and_then(|v| v.as_str()), Some("</script><!--comment-->\u{2028}\u{2029}"));
    }

    #[test]
    fn url_codec_base64_and_url_parser() {
        assert_eq!(url_encode("hej verden/æøå?x=1"), "hej%20verden%2F%C3%A6%C3%B8%C3%A5%3Fx%3D1");
        assert_eq!(url_decode("hej%20verden+nu%2F%C3%A6%C3%B8%C3%A5"), Some("hej verden+nu/æøå".into()));
        assert_eq!(url_decode("bad%2"), None);
        assert_eq!(url_decode("bad%ZZ"), None);

        let b64 = base64_encode(b"hello kumi!");
        assert_eq!(b64, "aGVsbG8ga3VtaSE=");
        assert_eq!(base64_decode(&b64), Some(b"hello kumi!".to_vec()));
        assert_eq!(base64_decode("aGVsbG8ga3VtaSE"), Some(b"hello kumi!".to_vec()));
        assert_eq!(base64_decode("bad!"), None);

        let u = Url::parse("https://Example.COM:443/a/b/page.html?foo=1&bar=hej%20du#sec").unwrap();
        assert_eq!(u.scheme, "https");
        assert_eq!(u.host, "example.com");
        assert_eq!(u.origin(), "https://example.com");
        assert_eq!(u.query_param("bar").as_deref(), Some("hej du"));
        assert_eq!(u.resolve("../img/logo.png").unwrap().as_string(), "https://example.com/a/img/logo.png");
        assert_eq!(u.resolve("/root?q=2").unwrap().as_string(), "https://example.com/root?q=2");
        assert_eq!(u.resolve("//cdn.example.com/x.js").unwrap().as_string(), "https://cdn.example.com/x.js");
        assert!(Url::parse("javascript:alert(1)").is_none());
    }

    #[test]
    fn markdown_safe_subset_and_xss_defense() {
        let render = |md: &str| {
            let mut out = String::new();
            markdown_into(&mut out, md);
            out
        };
        // Headings, emphasis, snake_case preservation, links, lists, tables, code blocks, quotes, hr
        let sample = "# Overskrift med **fed** & *kursiv*\n\n\
            Normal tekst med `foo_bar` og snake_case_navn samt ~~gammel~~.\n\
            Se [internt link](/nyheder/42) og [eksternt](https://example.com/a(b)) samt [mail](mailto:hi@example.com).\n\n\
            - Punkt 1\n  - Underpunkt\n- Punkt 2\n\n\
            1. Første\n2. Anden\n\n\
            | Navn | Værdi |\n| :--- | ---: |\n| **Æøå** | `100` |\n\n\
            > Citat med *vægt*\n\n\
            ---\n\n\
            ```rust\nlet x = \"<script>alert(1)</script>\";\n```\n";
        let html = render(sample);
        assert!(html.contains("<h1>Overskrift med <strong>fed</strong> &amp; <em>kursiv</em></h1>"), "{html}");
        assert!(html.contains("<code>foo_bar</code> og snake_case_navn samt <del>gammel</del>."), "{html}");
        assert!(html.contains("<a href=\"/nyheder/42\">internt link</a>"), "{html}");
        assert!(html.contains("<a href=\"https://example.com/a(b)\" rel=\"noopener noreferrer\">eksternt</a>"), "{html}");
        assert!(html.contains("<a href=\"mailto:hi@example.com\">mail</a>"), "{html}");
        assert!(html.contains("<ul>\n<li>Punkt 1\n<ul>\n<li>Underpunkt</li>\n</ul>\n</li>\n<li>Punkt 2</li>\n</ul>"), "{html}");
        assert!(html.contains("<ol>\n<li>Første</li>\n<li>Anden</li>\n</ol>"), "{html}");
        assert!(html.contains("<table>\n<thead><tr><th align=\"left\">Navn</th><th align=\"right\">Værdi</th></tr></thead>\n<tbody>\n<tr><td align=\"left\"><strong>Æøå</strong></td><td align=\"right\"><code>100</code></td></tr>\n</tbody>\n</table>"), "{html}");
        assert!(html.contains("<blockquote>\n<p>Citat med <em>vægt</em></p>\n</blockquote>"), "{html}");
        assert!(html.contains("<hr>\n"), "{html}");
        assert!(html.contains("<pre><code class=\"language-rust\">let x = &quot;&lt;script&gt;alert(1)&lt;/script&gt;&quot;;\n</code></pre>"), "{html}");

        // XSS vectors MUST NEVER produce raw HTML tags or executable hrefs.
        let xss = "<script>alert(1)</script>\n\
            <img src=x onerror=alert(1)>\n\
            [click](javascript:alert(1))\n\
            [click2](JaVaScRiPt:alert(1))\n\
            [data](data:text/html,<script>alert(1)</script>)\n\
            [proto](//evil.example/steal)\n\
            [ctrl](https://example.com/a\x00b)\n\
            ```html\" onmouseover=\"alert(1)\n<b>hi</b>\n```";
        let safe = render(xss);
        assert!(!safe.contains("<script>"), "{safe}");
        assert!(!safe.contains("<img"), "{safe}");
        assert!(!safe.contains("javascript:"), "{safe}");
        assert!(!safe.contains("data:text"), "{safe}");
        assert!(!safe.contains("//evil.example"), "{safe}");
        assert!(!safe.contains("onmouseover"), "{safe}");
        assert!(!safe.contains("<a href"), "{safe}");
        assert!(safe.contains("&lt;script&gt;alert(1)&lt;/script&gt;"), "{safe}");
        assert!(safe.contains("click"), "{safe}");
    }

    #[test]
    fn pg_vector_formats_finite_floats() {
        assert_eq!(pg_vector(&[]), "[]");
        assert_eq!(pg_vector(&[0.5, -1.25, f64::NAN, f64::INFINITY, 0.0]), "[0.5,-1.25,0,0,0]");
    }

    /// Every mark is a search for its end, and a line that opens many and ends none was read
    /// once per mark: a stored text of a megabyte held a thread for minutes, for every viewer.
    #[test]
    fn markdown_costs_what_its_length_allows_whatever_it_opens() {
        let n = 300_000;
        let began = std::time::Instant::now();
        let mut texts: Vec<String> =
            ["[", "[a](", "*a ", "_a ", "**a ", "~~a ", "*`", "[`", "` `` ", "\\[[", "> [", "- *a "].iter().map(|s| s.repeat(n / s.len())).collect();
        texts.push(format!("{}{}", "[".repeat(n / 2), "]".repeat(n / 2)));
        // Runs of every length, so that none has a partner.
        texts.push((1..700).map(|k| format!("{} ", "`".repeat(k))).collect());
        for text in &texts {
            let mut out = String::new();
            markdown_into(&mut out, text);
            assert!(out.len() < 8 * text.len() + 1000, "{} bytes became {}", text.len(), out.len());
        }
        // Read once per mark, any one of these takes longer than all of them may.
        assert!(began.elapsed().as_secs() < 30, "{:?}", began.elapsed());
    }

    #[test]
    fn a_wide_table_head_over_short_rows_does_not_multiply() {
        let text = format!("{}\n|-|\n{}", "|".repeat(100_000), "|\n".repeat(50_000));
        let mut out = String::new();
        markdown_into(&mut out, &text);
        assert!(out.len() < 40 * text.len(), "{} bytes became {}", text.len(), out.len());
        // A table someone wrote is filled as before.
        let mut out = String::new();
        markdown_into(&mut out, "|a|b|c|\n|-|-|-|\n|1|\n");
        assert!(out.contains("<tr><td>1</td><td></td><td></td></tr>"), "{out}");
    }
}
