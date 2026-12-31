//! A small JSON reader and the string writer generated code uses. No serde.

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl From<i64> for Json {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}
impl From<f64> for Json {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}
impl From<bool> for Json {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<String> for Json {
    fn from(value: String) -> Self {
        Self::Str(value)
    }
}
impl From<&str> for Json {
    fn from(value: &str) -> Self {
        Self::Str(value.to_owned())
    }
}

impl crate::http::Fields<'_> {
    /// Called after a successful list read. Empty arrays are present, omitted fields are not.
    pub fn has_list(&self, name: &str) -> bool {
        let present = self.tree(name).is_ok_and(|v| matches!(v, Some((Json::Arr(_), false)))) || self.typed(&[name]).iter().any(|(k, _)| k == name);
        // Input records used for replay must distinguish [] from an omitted list too.
        self.note_nested(name, &Ok(Some(crate::nested::Val::Bool(present))));
        present
    }

    fn scalar_list<T>(&self, name: &str, form: impl Fn(&str) -> Option<T>, json: impl Fn(&Json) -> Option<T>) -> Result<Vec<T>, String> {
        let invalid = || name.to_string();
        if self.typed(&[name]).iter().any(|(k, _)| k == name) {
            // texts also rejects a form/query list mixed with a JSON field.
            return self.texts(name)?.iter().map(|s| form(s.trim()).ok_or_else(invalid)).collect();
        }
        // Use the recorded field reader so a page's input key includes all its items.
        let Some(text) = self.json_text(name)? else { return Ok(Vec::new()) };
        let Json::Arr(items) = Json::parse(&text)? else { return Err(invalid()) };
        items.iter().map(|j| json(j).ok_or_else(invalid)).collect()
    }

    pub fn floats(&self, name: &str) -> Result<Vec<f64>, String> {
        self.scalar_list(name, |s| s.parse::<f64>().ok().filter(|v| v.is_finite()), Json::as_float)
    }
    pub fn bools(&self, name: &str) -> Result<Vec<bool>, String> {
        self.scalar_list(
            name,
            |s| match s {
                "true" | "on" | "1" => Some(true),
                "false" | "off" | "0" => Some(false),
                _ => None,
            },
            |v| if let Json::Bool(b) = v { Some(*b) } else { None },
        )
    }
}

impl Json {
    /// Read either a JSON integer or a floating-point number.
    pub fn as_f64(&self) -> Option<f64> {
        self.as_float()
    }

    /// Parse a JSON document from text (`Json::parse(&row.payload)`).
    pub fn parse(text: &str) -> Result<Json, String> {
        parse(text)
    }
    /// Construct a JSON `null`.
    pub fn null() -> Json {
        Json::Null
    }
    /// Construct a JSON boolean.
    pub fn bool(b: bool) -> Json {
        Json::Bool(b)
    }
    /// Construct a JSON integer.
    pub fn int_val(n: i64) -> Json {
        Json::Int(n)
    }
    /// Construct a JSON floating-point number (non-finite serializes as `null`).
    pub fn float_val(f: f64) -> Json {
        Json::Float(f)
    }
    /// Construct a JSON string.
    pub fn str(s: &str) -> Json {
        Json::Str(s.to_string())
    }
    /// Construct a JSON array from owned items.
    pub fn array(items: Vec<Json>) -> Json {
        Json::Arr(items)
    }
    /// Construct a JSON object from `(key, value)` pairs.
    pub fn object(pairs: &[(&str, Json)]) -> Json {
        Json::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    /// Walk a dotted path through objects and array indices (e.g. `"choices.0.message.content"`).
    pub fn path(&self, dotted: &str) -> Option<&Json> {
        if dotted.is_empty() {
            return Some(self);
        }
        let mut cur = self;
        for part in dotted.split('.') {
            cur = match cur {
                Json::Obj(kv) => kv.iter().find(|(k, _)| k == part).map(|(_, v)| v)?,
                Json::Arr(items) => items.get(part.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(cur)
    }
    pub fn text(&self, dotted: &str) -> Option<&str> {
        self.path(dotted)?.as_str()
    }
    pub fn int(&self, dotted: &str) -> Option<i64> {
        self.path(dotted)?.as_int()
    }
    pub fn float(&self, dotted: &str) -> Option<f64> {
        self.path(dotted)?.as_float()
    }
    pub fn flag(&self, dotted: &str) -> Option<bool> {
        match self.path(dotted)? {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn items(&self) -> &[Json] {
        match self {
            Json::Arr(a) => a.as_slice(),
            _ => &[],
        }
    }
    /// Consume a JSON array into an owned `Vec<Json>` (empty for non-arrays).
    pub fn into_items(self) -> Vec<Json> {
        match self {
            Json::Arr(a) => a,
            _ => Vec::new(),
        }
    }
    /// Clone the array items at `dotted` path into an owned `Vec<Json>` (empty if absent or not an array).
    pub fn path_items(&self, dotted: &str) -> Vec<Json> {
        match self.path(dotted) {
            Some(Json::Arr(a)) => a.clone(),
            _ => Vec::new(),
        }
    }
    /// Iteratively walk every node of a JSON tree (bounded depth 32, no recursion),
    /// invoking `f(dot_path, node)` in pre-order (root path is `""`).
    pub fn walk(&self, mut f: impl FnMut(&str, &Json)) {
        let mut stack: Vec<(String, &Json, usize)> = vec![(String::new(), self, 0)];
        while let Some((path, node, depth)) = stack.pop() {
            f(&path, node);
            if depth >= 32 {
                continue;
            }
            match node {
                Json::Obj(kv) => {
                    for (k, v) in kv.iter().rev() {
                        let next = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                        stack.push((next, v, depth + 1));
                    }
                }
                Json::Arr(items) => {
                    for (i, v) in items.iter().enumerate().rev() {
                        let next = if path.is_empty() { i.to_string() } else { format!("{path}.{i}") };
                        stack.push((next, v, depth + 1));
                    }
                }
                _ => {}
            }
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self { Some(s) } else { None }
    }
    pub fn as_int(&self) -> Option<i64> {
        if let Json::Int(n) = self { Some(*n) } else { None }
    }
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Json::Float(f) if f.is_finite() => Some(*f),
            Json::Int(n) => Some(*n as f64),
            _ => None,
        }
    }
    pub fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(n) => int_into(out, *n),
            // As `{:?}` writes it, a float reads back as the same float: `1.0`, not `1`,
            // and `1e300`, not 301 digits. One that is not a number is written as `null`.
            Json::Float(f) if f.is_finite() => {
                let _ = std::fmt::Write::write_fmt(out, format_args!("{f:?}"));
            }
            Json::Float(_) => out.push_str("null"),
            Json::Str(s) => str_into(out, s),
            Json::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            Json::Obj(kv) => {
                out.push('{');
                for (i, (k, v)) in kv.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    str_into(out, k);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        self.write(&mut s);
        s
    }
    /// Format with 2-space indentation for human-readable output or debugging.
    pub fn to_pretty_text(&self) -> String {
        let mut s = String::new();
        self.write_pretty(&mut s, 0);
        s
    }
    fn write_pretty(&self, out: &mut String, depth: usize) {
        match self {
            Json::Arr(a) if a.is_empty() => out.push_str("[]"),
            Json::Arr(a) => {
                out.push_str("[\n");
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    for _ in 0..depth + 1 {
                        out.push_str("  ");
                    }
                    v.write_pretty(out, depth + 1);
                }
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
                out.push(']');
            }
            Json::Obj(kv) if kv.is_empty() => out.push_str("{}"),
            Json::Obj(kv) => {
                out.push_str("{\n");
                for (i, (k, v)) in kv.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",\n");
                    }
                    for _ in 0..depth + 1 {
                        out.push_str("  ");
                    }
                    str_into(out, k);
                    out.push_str(": ");
                    v.write_pretty(out, depth + 1);
                }
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
                out.push('}');
            }
            _ => self.write(out),
        }
    }
}

impl std::fmt::Display for Json {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_text())
    }
}

/// Append `s` as a JSON string literal.
#[inline]
pub fn str_into(out: &mut String, s: &str) {
    out.reserve(s.len() + 2);
    out.push('"');
    // The usual case is a single copy. Keep the escape writer out of generated
    // row loops, and test all three conditions together in each 16-byte block.
    let special = |b| (b < 0x20) | (b == b'"') | (b == b'\\');
    let clean = crate::fmt::clean_prefix(s, special);
    if let Some(at) = s.as_bytes()[clean..].iter().copied().position(special) {
        escaped(out, s, clean + at);
    } else {
        out.push_str(s);
    }
    out.push('"');
}

// Only ASCII bytes need escaping. The first match is a character boundary
// even when the last clean block ended in the middle of a character.
#[cold]
fn escaped(out: &mut String, s: &str, first: usize) {
    let mut from = 0;
    for (i, b) in s.bytes().enumerate().skip(first) {
        if b >= 0x20 && b != b'"' && b != b'\\' {
            continue;
        }
        if i > from {
            out.push_str(&s[from..i]);
        }
        from = i + 1;
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            b => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let esc = [b'\\', b'u', b'0', b'0', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]];
                if let Ok(t) = std::str::from_utf8(&esc) {
                    out.push_str(t);
                }
            }
        }
    }
    if from < s.len() {
        out.push_str(&s[from..]);
    }
}

/// Append a whole number.
pub fn int_into(out: &mut String, n: i64) {
    // Short, nonnegative integers (counts, ids) can go straight to the
    // output without filling a scratch array and validating it as UTF-8.
    if !(0..10_000).contains(&n) {
        return crate::fmt::int_into(out, n);
    }
    let n = n as u32;
    if n >= 1000 {
        out.push(char::from(b'0' + (n / 1000) as u8));
    }
    if n >= 100 {
        out.push(char::from(b'0' + (n / 100 % 10) as u8));
    }
    if n >= 10 {
        out.push(char::from(b'0' + (n / 10 % 10) as u8));
    }
    out.push(char::from(b'0' + (n % 10) as u8));
}

/// Append a list of whole numbers as a JSON array.
pub fn ints_into(out: &mut String, list: &[i64]) {
    out.push('[');
    for (i, n) in list.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        int_into(out, *n);
    }
    out.push(']');
}

/// Append a list of texts as a JSON array.
pub fn strs_into(out: &mut String, list: &[String]) {
    out.push('[');
    for (i, s) in list.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        str_into(out, s);
    }
    out.push(']');
}

pub fn opt_str_into(out: &mut String, s: &Option<String>) {
    match s {
        Some(s) => str_into(out, s),
        None => out.push_str("null"),
    }
}

pub fn opt_int_into(out: &mut String, n: &Option<i64>) {
    match n {
        Some(n) => int_into(out, *n),
        None => out.push_str("null"),
    }
}

pub fn opt_bool_into(out: &mut String, b: &Option<bool>) {
    match b {
        Some(b) => out.push_str(if *b { "true" } else { "false" }),
        None => out.push_str("null"),
    }
}

/// Append a finite floating-point number as a JSON number (`null` if non-finite).
pub fn float_into(out: &mut String, f: f64) {
    use std::fmt::Write;
    if f.is_finite() {
        let v = if f == 0.0 { 0.0 } else { f };
        let _ = write!(out, "{v:?}");
    } else {
        out.push_str("null");
    }
}

pub fn opt_float_into(out: &mut String, f: &Option<f64>) {
    match f {
        Some(v) => float_into(out, *v),
        None => out.push_str("null"),
    }
}

/// Append a validated JSON text directly as a JSON value (not double-encoded as a string).
pub fn raw_into(out: &mut String, s: &str) {
    match parse(s) {
        Ok(v) => v.write(out),
        Err(_) => out.push_str("null"),
    }
}

pub fn opt_raw_into(out: &mut String, s: &Option<String>) {
    match s {
        Some(v) => raw_into(out, v),
        None => out.push_str("null"),
    }
}

/// True when every key/value in `expected_json` matches the corresponding value in `payload`
/// (recursively for nested JSON objects). Used by `jobs_queued = [{ input = { ... } }]`.
pub fn matches_subset(payload: &str, expected_json: &str) -> bool {
    let (Ok(got), Ok(want)) = (parse(payload), parse(expected_json)) else {
        return false;
    };
    json_subset(&got, &want)
}

fn json_subset(got: &Json, want: &Json) -> bool {
    match (got, want) {
        (Json::Obj(g), Json::Obj(w)) => w.iter().all(|(wk, wv)| g.iter().find(|(gk, _)| gk == wk).is_some_and(|(_, gv)| json_subset(gv, wv))),
        (Json::Arr(g), Json::Arr(w)) => g.len() == w.len() && g.iter().zip(w.iter()).all(|(a, b)| json_subset(a, b)),
        (Json::Float(a), Json::Float(b)) => (a - b).abs() <= 1e-9,
        (Json::Int(a), Json::Float(b)) => (*a as f64 - b).abs() <= 1e-9,
        (Json::Float(a), Json::Int(b)) => (a - *b as f64).abs() <= 1e-9,
        _ => got == want,
    }
}

pub fn parse(s: &str) -> Result<Json, String> {
    let mut p = P { b: s.as_bytes(), i: 0, depth: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return Err(format!("unexpected data at byte {}", p.i));
    }
    Ok(v)
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
    depth: u32,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }
    fn eat(&mut self, lit: &str) -> bool {
        if self.b[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }
    fn value(&mut self) -> Result<Json, String> {
        if self.depth > 64 {
            return Err("nested too deep".into());
        }
        match self.b.get(self.i) {
            None => Err("unexpected end".into()),
            Some(b'{') => {
                self.i += 1;
                self.depth += 1;
                let mut kv = Vec::new();
                loop {
                    self.ws();
                    if self.eat("}") {
                        break;
                    }
                    if !kv.is_empty() {
                        if !self.eat(",") {
                            return Err(format!("expected , or }} at byte {}", self.i));
                        }
                        self.ws();
                    }
                    let k = self.string()?;
                    self.ws();
                    if !self.eat(":") {
                        return Err(format!("expected : at byte {}", self.i));
                    }
                    self.ws();
                    kv.push((k, self.value()?));
                }
                self.depth -= 1;
                Ok(Json::Obj(kv))
            }
            Some(b'[') => {
                self.i += 1;
                self.depth += 1;
                let mut a = Vec::new();
                loop {
                    self.ws();
                    if self.eat("]") {
                        break;
                    }
                    if !a.is_empty() {
                        if !self.eat(",") {
                            return Err(format!("expected , or ] at byte {}", self.i));
                        }
                        self.ws();
                    }
                    a.push(self.value()?);
                }
                self.depth -= 1;
                Ok(Json::Arr(a))
            }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') if self.eat("true") => Ok(Json::Bool(true)),
            Some(b'f') if self.eat("false") => Ok(Json::Bool(false)),
            Some(b'n') if self.eat("null") => Ok(Json::Null),
            Some(c) if *c == b'-' || c.is_ascii_digit() => {
                // A number as the grammar has it and no other way (RFC 8259): an optional
                // minus, then `0` or digits that do not begin with one, then a fraction and
                // an exponent that each have at least one digit. What Rust's own number
                // readers would also take (`007`, `1.`, `-.5`) is refused here first.
                let st = self.i;
                let digits = |p: &mut Self| {
                    let from = p.i;
                    while p.b.get(p.i).is_some_and(u8::is_ascii_digit) {
                        p.i += 1;
                    }
                    p.i - from
                };
                let bad = |p: &Self| format!("bad number at byte {}", p.i.min(p.b.len()));
                if self.b[self.i] == b'-' {
                    self.i += 1;
                }
                let whole = digits(self);
                if whole == 0 || (whole > 1 && self.b[self.i - whole] == b'0') {
                    return Err(bad(self));
                }
                let mut float = false;
                if self.b.get(self.i) == Some(&b'.') {
                    self.i += 1;
                    float = true;
                    if digits(self) == 0 {
                        return Err(bad(self));
                    }
                }
                if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
                    self.i += 1;
                    float = true;
                    if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                        self.i += 1;
                    }
                    if digits(self) == 0 {
                        return Err(bad(self));
                    }
                }
                // What follows a number ends it: a letter, a dot or a sign right behind it
                // is not another value.
                if self.b.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'-')) {
                    return Err(bad(self));
                }
                let t = std::str::from_utf8(&self.b[st..self.i]).map_err(|_| "bad number")?;
                if float {
                    // `1e999` parses to infinity, which no JSON number is.
                    t.parse().ok().filter(|f: &f64| f.is_finite()).map(Json::Float).ok_or_else(|| format!("bad number {t}"))
                } else if let Ok(n) = t.parse::<i64>() {
                    Ok(Json::Int(n))
                } else {
                    // Integers outside `i64` (e.g. `u64::MAX = 18446744073709551615` from external JSON APIs)
                    // are valid RFC 8259 numbers: fall back to finite f64 just like JS `JSON.parse`.
                    t.parse().ok().filter(|f: &f64| f.is_finite()).map(Json::Float).ok_or_else(|| format!("bad number {t}"))
                }
            }
            Some(_) => Err(format!("unexpected character at byte {}", self.i)),
        }
    }
    fn string(&mut self) -> Result<String, String> {
        if self.b.get(self.i) != Some(&b'"') {
            return Err(format!("expected string at byte {}", self.i));
        }
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.b.get(self.i).ok_or("unterminated string")?;
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = *self.b.get(self.i).ok_or("unterminated escape")?;
                    self.i += 1;
                    match e {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let mut cp = self.hex4()?;
                            // Half a surrogate pair is no character: it is refused, not
                            // replaced, and a high half is only joined with a low half.
                            if (0xD800..0xDC00).contains(&cp) && self.b[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err("bad \\u escape: half a surrogate pair".into());
                                }
                                cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                            }
                            let ch = char::from_u32(cp).ok_or("bad \\u escape: half a surrogate pair")?;
                            out.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                        }
                        _ => return Err("bad escape".into()),
                    }
                }
                // A control character is written with an escape, never as itself.
                c if c < 0x20 => return Err(format!("a control character in a string at byte {}: write it as an escape", self.i - 1)),
                c => out.push(c),
            }
        }
        String::from_utf8(out).map_err(|_| "string is not UTF-8".into())
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).ok_or("bad \\u escape")?;
        self.i += 4;
        // `from_str_radix` alone would take a sign: `\u+041`.
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return Err("bad \\u escape".into());
        }
        u32::from_str_radix(std::str::from_utf8(h).map_err(|_| "bad \\u escape")?, 16).map_err(|_| "bad \\u escape".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let j = parse(r#" {"a": 1, "b": [true, null, -2.5], "c": "x\"y\né😀"} "#).unwrap();
        assert_eq!(j.get("a"), Some(&Json::Int(1)));
        assert_eq!(j.get("c").unwrap().as_str(), Some("x\"y\né😀"));
        assert_eq!(parse(&j.to_text()).unwrap(), j);
        assert!(parse("{\"a\":1,}").is_err());
        assert!(parse("[1 2]").is_err());
    }

    #[test]
    fn strings_are_written_as_literals_a_parser_reads_back() {
        let lit = |t: &str| {
            let mut s = String::new();
            str_into(&mut s, t);
            s
        };
        assert_eq!(lit(""), r#""""#);
        assert_eq!(lit("plain text"), r#""plain text""#);
        assert_eq!(lit("a\"b\\c"), r#""a\"b\\c""#);
        assert_eq!(lit("\"\""), r#""\"\"""#);
        assert_eq!(lit("line\nbreak\ttab\rret"), r#""line\nbreak\ttab\rret""#);
        assert_eq!(lit("\u{0}\u{1}\u{1f}"), r#""\u0000\u0001\u001f""#);
        assert_eq!(lit("é\"日本\\😀"), r#""é\"日本\\😀""#);
        for n in 0..=33 {
            let text = format!("{}😀\\\"\n", "a".repeat(n));
            assert_eq!(lit(&text), format!(r#""{}😀\\\"\n""#, "a".repeat(n)));
        }
        // Whatever goes in comes back out of a parser unchanged.
        for t in ["", "x", "\"", "\\", "a\u{7}b\u{1b}", "tab\tend\n", "é😀\u{7f}", "\\\"\\\"", "ends with \\"] {
            assert_eq!(parse(&lit(t)).unwrap(), Json::Str(t.to_string()), "{t:?}");
        }
        let mut s = String::new();
        opt_int_into(&mut s, &Some(-42));
        opt_int_into(&mut s, &None);
        assert_eq!(s, "-42null");
        assert_eq!(Json::Arr(vec![Json::Int(i64::MIN), Json::Int(0), Json::Int(i64::MAX)]).to_text(), format!("[{},0,{}]", i64::MIN, i64::MAX));
    }

    #[test]
    fn short_integers_and_their_neighbors_use_decimal_notation() {
        let mut out = String::new();
        for n in (-1..=10_000).chain([i64::MIN, i64::MAX]) {
            out.clear();
            int_into(&mut out, n);
            assert_eq!(out, n.to_string());
        }
    }

    #[test]
    fn path_helpers_read_nested_objects_and_arrays() {
        let v = Json::parse(r#"{"choices":[{"message":{"content":"Hej København"},"score":0.95,"ok":true,"n":42}]}"#).unwrap();
        assert_eq!(v.text("choices.0.message.content"), Some("Hej København"));
        assert_eq!(v.int("choices.0.n"), Some(42));
        assert_eq!(v.float("choices.0.score"), Some(0.95));
        assert_eq!(v.flag("choices.0.ok"), Some(true));
        assert_eq!(v.path("choices").unwrap().items().len(), 1);
        assert_eq!(v.text("choices.5.missing"), None);
        assert!(Json::parse("").is_err());
    }

    #[test]
    fn walk_traverses_nested_json_without_recursion() {
        let v = Json::parse(r#"{"@graph":[{"@type":"Event","name":"Talk"},{"@type":"Org","nested":{"ok":true}}]}"#).unwrap();
        let mut seen = Vec::new();
        v.walk(|path, node| {
            if let Some(s) = node.as_str() {
                seen.push((path.to_string(), s.to_string()));
            }
        });
        assert_eq!(seen, vec![("@graph.0.@type".into(), "Event".into()), ("@graph.0.name".into(), "Talk".into()), ("@graph.1.@type".into(), "Org".into()),]);
    }

    #[test]
    fn display_matches_to_text() {
        let v = Json::object(&[("ok", Json::bool(true)), ("n", Json::int_val(7))]);
        assert_eq!(v.to_string(), v.to_text());
        assert_eq!(format!("{v}"), r#"{"ok":true,"n":7}"#);
    }

    #[test]
    fn parses_integers_beyond_i64_as_finite_float() {
        let doc =
            Json::parse(r#"{"max_u64":18446744073709551615,"neg_big":-9223372036854775809,"max_i64":9223372036854775807,"min_i64":-9223372036854775808}"#)
                .expect("u64::MAX must parse as Json::Float");
        assert_eq!(doc.int("max_i64"), Some(i64::MAX));
        assert_eq!(doc.int("min_i64"), Some(i64::MIN));
        assert!(matches!(doc.get("max_u64"), Some(Json::Float(f)) if f.is_finite() && *f > 1.8e19));
        assert!(matches!(doc.get("neg_big"), Some(Json::Float(f)) if f.is_finite() && *f < -9.2e18));
        // Non-finite overflow (400-digit integer) is still rejected.
        let huge = "9".repeat(400);
        assert!(Json::parse(&huge).is_err());
    }
}
