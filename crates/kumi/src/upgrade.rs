//! The format of an app's files, and `kumi upgrade`, which takes an app from one format to
//! the next.
//!
//! `kumi.toml` says which format the app is written in (`format = 1`; an app without the
//! line is format 1). A kumi reads exactly one format, `FORMAT`. It refuses a newer one
//! with what to install, and an older one with `kumi upgrade`.
//!
//! A change to what `kumi.toml` or a `spec.toml` may say, after which a file that was right
//! is wrong or means something else, raises `FORMAT` by one and adds one `Step` to `STEPS`.
//! `kumi upgrade` runs the steps between the app's format and this kumi's, in order, on
//! the text of the files: a step names the key or value it changes and everything else in the
//! file (comments, order, spacing) stays as it was written.
// The tools a step rewrites files with are used by the steps. Until there is a first step,
// the tests are their only caller.
#![allow(dead_code)]

use crate::diag::Diags;
use std::ops::Range;
use std::path::Path;
use toml::de::{DeTable, DeValue};

/// The format this kumi reads, and the one `kumi init` writes.
pub const FORMAT: u32 = 1;

/// One change of format.
pub struct Step {
    /// The format the step reads.
    pub from: u32,
    /// The format it leaves: always `from + 1`.
    pub to: u32,
    /// What changes for an app, in a line. Printed by `kumi upgrade`.
    pub what: &'static str,
    /// Rewrite the files. It must leave alone what is already in the new form: a step is
    /// run a second time on its own result, and that run may change nothing. (An upgrade
    /// that was cut off after writing some files starts over from them.)
    pub run: fn(&mut Files) -> Result<(), String>,
}

/// Every step there has been, oldest first: `STEPS[n]` goes from format `n + 1` to `n + 2`.
/// There is none yet: format 1 is the first.
pub const STEPS: &[Step] = &[];

/// One non-breaking deprecation within the current format.
///
/// Deprecations emit `Severity::Warning` diagnostics during `kumi check` / `kumi test` / `kumi build`
/// without breaking existing apps, and `kumi upgrade` can automatically rewrite them in place
/// (with the same idempotency and syntax checks as format `STEPS`).
pub struct Deprecation {
    /// Stable warning code (e.g. `"W001"`).
    pub code: &'static str,
    /// Version that introduced the deprecation (e.g. `"0.1.33"`).
    pub since: &'static str,
    /// One-line summary printed by `kumi upgrade`.
    pub what: &'static str,
    /// Inspect the app's files and push `Severity::Warning` diagnostics onto `d`.
    pub check: fn(&Files, &mut Diags),
    /// Rewrite the deprecated pattern to its modern form. Must be idempotent.
    pub rewrite: fn(&mut Files) -> Result<(), String>,
}

/// Active non-breaking deprecations for the current format.
pub const DEPRECATIONS: &[Deprecation] = &[];

/// Run all active deprecation checks on `root`, emitting `Severity::Warning` diagnostics.
/// Fast no-op when `DEPRECATIONS` is empty.
pub fn check_deprecations(root: &Path, d: &mut Diags) {
    if DEPRECATIONS.is_empty() {
        return;
    }
    if let Ok(files) = Files::load(root) {
        check_deprecations_with(&files, DEPRECATIONS, d);
    }
}

/// Run a specific deprecation table against loaded `Files`.
pub fn check_deprecations_with(files: &Files, deprecations: &[Deprecation], d: &mut Diags) {
    for dep in deprecations {
        (dep.check)(files, d);
    }
}

/// A path into a TOML file: one name per level. `*` stands for every key of a table and
/// every element of a list (`["query", "*", "returns"]`, `["example", "*", "ok"]`).
pub type At<'a> = &'a [&'a str];

/// One TOML file as it is written. Changes are made to the text at the place the parser
/// found the key or value, so nothing else moves.
#[derive(Clone, PartialEq)]
pub struct Doc {
    /// The file, as a path from the app folder.
    pub file: String,
    text: String,
}

/// How a key's value is written.
#[derive(Clone, Copy, PartialEq)]
enum Written {
    /// On the right of `key = `: a string, a number, a list, a table in braces.
    Value,
    /// A table under its own `[header]`. Its key is the last name in the header.
    Header,
    /// One table of a list written as `[[header]]`s.
    Element,
    /// A name in the middle of a dotted key or header: it is written once per use.
    Dotted,
}

/// Where a key and its value stand in the text.
#[derive(Clone)]
struct Found {
    key: Range<usize>,
    /// The value as written; for a table under a header, the header.
    value: Range<usize>,
    written: Written,
    /// When the value is a table: its keys, and where its last value ends.
    keys: Vec<String>,
    last: Option<usize>,
}

fn collect(table: &DeTable, path: At, out: &mut Vec<Found>) {
    let Some((first, rest)) = path.split_first() else { return };
    let found = |key: &Range<usize>, value: Range<usize>, written: Written, t: Option<&DeTable>| Found {
        key: key.clone(),
        value,
        written,
        keys: t.map(|t| t.iter().map(|(k, _)| k.get_ref().to_string()).collect()).unwrap_or_default(),
        last: t.and_then(|t| t.iter().map(|(_, v)| v.span().end).max()),
    };
    for (k, v) in table.iter().filter(|(k, _)| *first == "*" || k.get_ref() == first) {
        match v.get_ref() {
            // A list of tables under `[[header]]`s: the first table stands where the list does.
            DeValue::Array(a) if a.first().is_some_and(|e| e.span() == v.span()) => {
                // The list is looked into without using up a name: `["example", "name"]`
                // and `["example", "*", "name"]` both mean every example's name.
                let rest = match rest {
                    ["*", deeper @ ..] => deeper,
                    other => other,
                };
                for e in a.iter() {
                    let DeValue::Table(t) = e.get_ref() else { continue };
                    match rest {
                        [] => out.push(found(&k.span(), e.span(), Written::Element, Some(t))),
                        _ => collect(t, rest, out),
                    }
                }
            }
            DeValue::Table(t) => match rest {
                [] => {
                    let written = if v.span() == k.span() {
                        Written::Dotted
                    } else if k.span().start > v.span().start {
                        Written::Header
                    } else {
                        Written::Value
                    };
                    out.push(found(&k.span(), v.span(), written, Some(t)));
                }
                _ => collect(t, rest, out),
            },
            _ if rest.is_empty() => out.push(found(&k.span(), v.span(), Written::Value, None)),
            _ => {}
        }
    }
}

fn is_bare_key(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Doc {
    pub fn new(file: impl Into<String>, text: impl Into<String>) -> Doc {
        Doc { file: file.into(), text: text.into() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// For a change no other function here can make. The caller keeps the file valid TOML.
    pub fn set_text(&mut self, text: String) {
        self.text = text;
    }

    fn parsed(&self) -> Result<toml::Spanned<DeTable<'_>>, String> {
        DeTable::parse(&self.text).map_err(|e| format!("{}: not valid TOML: {}", self.file, e.to_string().trim().replace('\n', " | ")))
    }

    fn find(&self, at: At) -> Result<Vec<Found>, String> {
        let mut out = Vec::new();
        collect(self.parsed()?.get_ref(), at, &mut out);
        // Later places first, so that changing one leaves the others where they were found.
        out.sort_by_key(|f| std::cmp::Reverse(f.value.start));
        Ok(out)
    }

    fn not_one_value(&self, at: At) -> String {
        format!("{}: `{}` is a table under a header, not one value: change its keys one by one", self.file, at.join("."))
    }

    /// Where the line after the one `at` is on begins. A last line without a line break gets one.
    fn next_line(&mut self, at: usize) -> usize {
        match self.text[at..].find('\n') {
            Some(i) => at + i + 1,
            None => {
                self.text.push('\n');
                self.text.len()
            }
        }
    }

    /// The values at `at`, as they are written (a string with its quotes), in file order.
    pub fn values(&self, at: At) -> Result<Vec<String>, String> {
        Ok(self.find(at)?.iter().rev().filter(|f| f.written == Written::Value).map(|f| self.text[f.value.clone()].to_string()).collect())
    }

    pub fn has(&self, at: At) -> Result<bool, String> {
        Ok(!self.find(at)?.is_empty())
    }

    /// Give the key at `at` another name. Returns how many were renamed.
    pub fn rename_key(&mut self, at: At, to: &str) -> Result<usize, String> {
        if !is_bare_key(to) {
            return Err(format!("`{to}` cannot be written as a key without quotes"));
        }
        let found = self.find(at)?;
        if found.iter().any(|f| matches!(f.written, Written::Element | Written::Dotted)) {
            return Err(format!("{}: `{}` is written once in every header that uses it; rename it there with `set_text`", self.file, at.join(".")));
        }
        for f in &found {
            self.text.replace_range(f.key.clone(), to);
        }
        Ok(found.len())
    }

    /// Replace the value at `at` with `value`, written as TOML (`"\"text\""`, `"3"`,
    /// `"[\"a\"]"`). A table under a `[header]` has no single value and is refused.
    pub fn set_value(&mut self, at: At, value: &str) -> Result<usize, String> {
        self.map_values(at, |_| Some(value.to_string()))
    }

    /// Replace each value at `at` with what `f` makes of it as written; `None` leaves it.
    /// Returns how many changed.
    pub fn map_values(&mut self, at: At, f: impl Fn(&str) -> Option<String>) -> Result<usize, String> {
        let found = self.find(at)?;
        let mut n = 0;
        for x in &found {
            if x.written != Written::Value {
                return Err(self.not_one_value(at));
            }
            if let Some(new) = f(&self.text[x.value.clone()]).filter(|new| *new != self.text[x.value.clone()]) {
                self.text.replace_range(x.value.clone(), &new);
                n += 1;
            }
        }
        Ok(n)
    }

    /// Take out the key at `at` with its value. A line that held nothing else goes with it;
    /// a comment after the value stays, on a line of its own. Returns how many were removed.
    pub fn remove(&mut self, at: At) -> Result<usize, String> {
        let found = self.find(at)?;
        let blank = [' ', '\t'];
        for f in &found {
            if f.written != Written::Value {
                return Err(self.not_one_value(at));
            }
            let line_start = self.text[..f.key.start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = self.text[f.value.end..].find('\n').map_or(self.text.len(), |i| f.value.end + i);
            let (before, after) = (&self.text[line_start..f.key.start], &self.text[f.value.end..line_end]);
            if before.trim().is_empty() && (after.trim().is_empty() || after.trim_start().starts_with('#')) {
                // The pair has its line (or lines) to itself.
                let kept = if after.trim().is_empty() { String::new() } else { format!("{before}{}\n", after.trim()) };
                self.text.replace_range(line_start..(line_end + 1).min(self.text.len()), &kept);
                continue;
            }
            // One of several in a `{ ... }`: it goes with the comma after it, or else the one before.
            let tail = self.text[f.value.end..].trim_start_matches(blank);
            let range = match tail.strip_prefix(',') {
                Some(rest) => f.key.start..self.text.len() - rest.trim_start_matches(blank).len(),
                None => {
                    let head = self.text[..f.key.start].trim_end_matches(blank);
                    match head.strip_suffix(',') {
                        Some(h) => h.len()..f.value.end,
                        // The only one: `{ a = 1 }` becomes `{ }`.
                        None => f.key.start..self.text.len() - tail.len(),
                    }
                }
            };
            self.text.replace_range(range, "");
        }
        Ok(found.len())
    }

    /// Add `key = value` (the value written as TOML) to the table at `table`, after what
    /// it holds; `&[]` is the top of the file, before the first `[header]`. A table that
    /// already has the key is left as it is, and so is a value that is not a table.
    /// Returns how many tables got the key.
    pub fn insert(&mut self, table: At, key: &str, value: &str) -> Result<usize, String> {
        if !is_bare_key(key) {
            return Err(format!("`{key}` cannot be written as a key without quotes"));
        }
        if table.is_empty() {
            // After the last value that is written before the first header.
            let top = self.find(&["*"])?;
            if top.iter().any(|f| self.text[f.key.clone()].trim_matches(['"', '\'']) == key) {
                return Ok(0);
            }
            let last = top.iter().filter_map(|f| if f.written == Written::Value { Some(f.value.end) } else { None }).max();
            let at = match last {
                Some(end) => self.next_line(end),
                None => 0,
            };
            self.text.insert_str(at, &format!("{key} = {value}\n"));
            return Ok(1);
        }
        let mut n = 0;
        for f in self.find(table)? {
            let written = &self.text[f.value.clone()];
            if f.keys.iter().any(|k| k == key) {
                continue;
            }
            match f.written {
                Written::Header | Written::Element => {
                    let at = self.next_line(f.last.unwrap_or(f.value.end));
                    self.text.insert_str(at, &format!("{key} = {value}\n"));
                }
                Written::Value if written.starts_with('{') => {
                    let inner = written[1..written.len() - 1].trim().trim_end_matches(',').trim_end();
                    let new = if inner.is_empty() { format!("{{ {key} = {value} }}") } else { format!("{{ {inner}, {key} = {value} }}") };
                    self.text.replace_range(f.value.clone(), &new);
                }
                Written::Value => continue,
                Written::Dotted => return Err(format!("{}: `{}` is part of a dotted key, not a table a key can be added to", self.file, table.join("."))),
            }
            n += 1;
        }
        Ok(n)
    }
}

/// One `body.rs` script file as written. Codemod helpers scan Rust tokens so replacements
/// touch code only and never alter string literals, raw strings, char literals, or comments.
#[derive(Clone, PartialEq)]
pub struct BodyDoc {
    pub file: String,
    text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RustSpanKind {
    Code,
    Skip,
}

/// Split Rust source into contiguous `Code` and `Skip` (comments, strings, raw strings, char literals) spans.
fn rust_spans(src: &str) -> Result<Vec<(RustSpanKind, Range<usize>)>, String> {
    let b = src.as_bytes();
    let mut out: Vec<(RustSpanKind, Range<usize>)> = Vec::new();
    let mut i = 0;
    let mut code_start = 0;
    let push_code = |out: &mut Vec<(RustSpanKind, Range<usize>)>, start: usize, end: usize| {
        if start < end {
            out.push((RustSpanKind::Code, start..end));
        }
    };
    while i < b.len() {
        // Line comment `//...`
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            push_code(&mut out, code_start, i);
            let start = i;
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            out.push((RustSpanKind::Skip, start..i));
            code_start = i;
            continue;
        }
        // Nested block comment `/* ... */`
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            push_code(&mut out, code_start, i);
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < b.len() && depth > 0 {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth > 0 {
                return Err("unterminated block comment".into());
            }
            out.push((RustSpanKind::Skip, start..i));
            code_start = i;
            continue;
        }
        // Raw string `r"..."`, `r#"..."#`, `br#"..."#`
        let raw_prefix = if b[i] == b'r' {
            Some(i + 1)
        } else if b[i] == b'b' && b.get(i + 1) == Some(&b'r') {
            Some(i + 2)
        } else {
            None
        };
        if let Some(mut j) = raw_prefix {
            let prev_ident = i > 0 && is_rust_ident_byte(b[i - 1]);
            if !prev_ident {
                let mut hashes = 0usize;
                while j < b.len() && b[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) == Some(&b'"') {
                    push_code(&mut out, code_start, i);
                    let start = i;
                    j += 1;
                    let mut closed = false;
                    while j < b.len() {
                        if b[j] == b'"' {
                            let mut k = 0;
                            while k < hashes && b.get(j + 1 + k) == Some(&b'#') {
                                k += 1;
                            }
                            if k == hashes {
                                j += 1 + hashes;
                                closed = true;
                                break;
                            }
                        }
                        j += 1;
                    }
                    if !closed {
                        return Err("unterminated raw string literal".into());
                    }
                    out.push((RustSpanKind::Skip, start..j));
                    i = j;
                    code_start = i;
                    continue;
                }
            }
        }
        // Normal string `"..."` (or byte string `b"..."`)
        let str_start = if b[i] == b'"' {
            Some((i, i + 1))
        } else if b[i] == b'b' && b.get(i + 1) == Some(&b'"') && !(i > 0 && is_rust_ident_byte(b[i - 1])) {
            Some((i, i + 2))
        } else {
            None
        };
        if let Some((start, mut j)) = str_start {
            push_code(&mut out, code_start, start);
            let mut closed = false;
            while j < b.len() {
                if b[j] == b'\\' {
                    j = (j + 2).min(b.len());
                } else if b[j] == b'"' {
                    j += 1;
                    closed = true;
                    break;
                } else {
                    j += 1;
                }
            }
            if !closed {
                return Err("unterminated string literal".into());
            }
            out.push((RustSpanKind::Skip, start..j));
            i = j;
            code_start = i;
            continue;
        }
        // Char literal `'a'`, `'\n'`, `'\u{...}'` (distinguished from lifetimes `'a` by closing `'`)
        if b[i] == b'\'' {
            let mut j = i + 1;
            let is_char = if b.get(j) == Some(&b'\\') {
                j += 2;
                while j < b.len() && b[j] != b'\'' && b[j] != b'\n' && j - i <= 16 {
                    j += 1;
                }
                b.get(j) == Some(&b'\'')
            } else if let Some(ch) = src[j..].chars().next() {
                j += ch.len_utf8();
                b.get(j) == Some(&b'\'')
            } else {
                false
            };
            if is_char {
                push_code(&mut out, code_start, i);
                out.push((RustSpanKind::Skip, i..j + 1));
                i = j + 1;
                code_start = i;
                continue;
            }
        }
        i += 1;
    }
    push_code(&mut out, code_start, b.len());
    Ok(out)
}

fn is_rust_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl BodyDoc {
    pub fn new(file: impl Into<String>, text: impl Into<String>) -> BodyDoc {
        BodyDoc { file: file.into(), text: text.into() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: String) {
        self.text = text;
    }

    /// Basic lexical sanity check: literals/comments close and `()`, `{}`, `[]` balance.
    pub fn check_syntax(&self) -> Result<(), String> {
        let spans = rust_spans(&self.text).map_err(|e| format!("{}: {e}", self.file))?;
        let mut stack: Vec<u8> = Vec::new();
        for (kind, range) in spans {
            if kind != RustSpanKind::Code {
                continue;
            }
            for &ch in self.text[range].as_bytes() {
                match ch {
                    b'(' | b'{' | b'[' => stack.push(ch),
                    b')' if stack.pop() != Some(b'(') => return Err(format!("{}: unmatched `)`", self.file)),
                    b'}' if stack.pop() != Some(b'{') => return Err(format!("{}: unmatched `}}`", self.file)),
                    b']' if stack.pop() != Some(b'[') => return Err(format!("{}: unmatched `]`", self.file)),
                    _ => {}
                }
            }
        }
        if let Some(open) = stack.pop() {
            return Err(format!("{}: unclosed `{}`", self.file, open as char));
        }
        Ok(())
    }

    /// Rewrite every code-only token segment with `f`, leaving comments and string literals untouched.
    pub fn map_code(&mut self, mut f: impl FnMut(&str) -> String) -> Result<usize, String> {
        let spans = rust_spans(&self.text).map_err(|e| format!("{}: {e}", self.file))?;
        let mut out = String::with_capacity(self.text.len());
        let mut changed = 0usize;
        for (kind, range) in spans {
            let slice = &self.text[range];
            if kind == RustSpanKind::Code {
                let next = f(slice);
                if next != slice {
                    changed += 1;
                }
                out.push_str(&next);
            } else {
                out.push_str(slice);
            }
        }
        self.text = out;
        Ok(changed)
    }

    /// Replace a dotted or path-qualified expression (e.g. `cx.mail.send`, `Error::Invalid`)
    /// in code segments only, respecting identifier boundaries at both ends.
    pub fn replace_call_path(&mut self, from: &str, to: &str) -> Result<usize, String> {
        if from.is_empty() || from == to {
            return Ok(0);
        }
        let mut total = 0usize;
        let check_left = from.as_bytes().first().is_some_and(|b| is_rust_ident_byte(*b));
        let check_right = from.as_bytes().last().is_some_and(|b| is_rust_ident_byte(*b));
        self.map_code(|code| {
            let mut out = String::with_capacity(code.len());
            let mut pos = 0;
            let bytes = code.as_bytes();
            while let Some(rel) = code[pos..].find(from) {
                let start = pos + rel;
                let end = start + from.len();
                let left_ok = !check_left || start == 0 || !is_rust_ident_byte(bytes[start - 1]);
                let right_ok = !check_right || end == bytes.len() || !is_rust_ident_byte(bytes[end]);
                if left_ok && right_ok {
                    out.push_str(&code[pos..start]);
                    out.push_str(to);
                    pos = end;
                    total += 1;
                } else {
                    out.push_str(&code[pos..start + 1]);
                    pos = start + 1;
                }
            }
            out.push_str(&code[pos..]);
            out
        })?;
        Ok(total)
    }

    /// Rename a method call `<receiver>.<from>(` to `<receiver>.<to>(` in code segments only.
    pub fn rename_method(&mut self, receiver: &str, from: &str, to: &str) -> Result<usize, String> {
        self.replace_call_path(&format!("{receiver}.{from}("), &format!("{receiver}.{to}("))
    }

    /// Replace a whole identifier in code segments only.
    pub fn replace_ident(&mut self, from: &str, to: &str) -> Result<usize, String> {
        self.replace_call_path(from, to)
    }
}

/// The files of an app that a step may rewrite.
#[derive(Clone, PartialEq)]
pub struct Files {
    /// `kumi.toml`.
    pub app: Doc,
    /// Every `scripts/<shard>/<name>/spec.toml`, in name order.
    pub specs: Vec<Doc>,
    /// Every `scripts/<shard>/<name>/body.rs`, in name order.
    pub bodies: Vec<BodyDoc>,
}

impl Files {
    pub fn load(root: &Path) -> Result<Files, String> {
        let read_doc = |rel: &str| std::fs::read_to_string(root.join(rel)).map(|text| Doc::new(rel, text)).map_err(|e| format!("{rel}: cannot read: {e}"));
        let read_body = |rel: &str| std::fs::read_to_string(root.join(rel)).map(|text| BodyDoc::new(rel, text)).map_err(|e| format!("{rel}: cannot read: {e}"));
        let folders = |dir: &Path| -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect();
            v.sort();
            v
        };
        let mut specs = Vec::new();
        let mut bodies = Vec::new();
        for shard in folders(&root.join("scripts")) {
            for name in folders(&root.join("scripts").join(&shard)) {
                let spec_rel = format!("scripts/{shard}/{name}/spec.toml");
                if root.join(&spec_rel).exists() {
                    specs.push(read_doc(&spec_rel)?);
                }
                let body_rel = format!("scripts/{shard}/{name}/body.rs");
                if root.join(&body_rel).exists() {
                    bodies.push(read_body(&body_rel)?);
                }
            }
        }
        Ok(Files { app: read_doc("kumi.toml")?, specs, bodies })
    }

    fn all_toml(&self) -> impl Iterator<Item = &Doc> {
        std::iter::once(&self.app).chain(&self.specs)
    }

    fn all_texts(&self) -> impl Iterator<Item = (&str, &str)> {
        std::iter::once((self.app.file.as_str(), self.app.text()))
            .chain(self.specs.iter().map(|d| (d.file.as_str(), d.text())))
            .chain(self.bodies.iter().map(|b| (b.file.as_str(), b.text())))
    }
}

/// The format `kumi.toml` names: 1 when it names none.
pub fn format_of(t: &toml::Table) -> Result<u32, String> {
    match t.get("format") {
        None => Ok(1),
        Some(toml::Value::Integer(n)) if (1..=i64::from(u32::MAX)).contains(n) => Ok(*n as u32),
        Some(_) => Err("`format` in kumi.toml must be a whole number, 1 or more".into()),
    }
}

fn newer(found: u32, reads: u32) -> (String, String) {
    (
        format!("this app is written in format {found}, and this kumi ({}) reads format {reads}", env!("CARGO_PKG_VERSION")),
        format!(
            "install a newer kumi, one that reads format {found} (`kumi version` prints what an installed one reads; the README has how to install the newest), then run the command again"
        ),
    )
}

/// Called where `kumi.toml` is read: whether this kumi reads the app's format and
/// satisfies any per-project version pin (`kumi = "..."` in `kumi.toml` or `.kumi-version`).
pub fn accept_root(root: &Path, t: &toml::Table, d: &mut Diags) -> bool {
    if !accept_as(t, FORMAT, d) {
        return false;
    }
    accept_pin(root, t, crate::self_update::SemVer::current(), d)
}

/// Called where only `kumi.toml` is available (tests).
pub fn accept(t: &toml::Table, d: &mut Diags) -> bool {
    accept_as(t, FORMAT, d)
}

fn accept_pin(root: &Path, t: &toml::Table, current: crate::self_update::SemVer, d: &mut Diags) -> bool {
    let pin = match crate::self_update::pinned_in_table(root, t) {
        Ok(Some(p)) => p,
        Ok(None) => return true,
        Err(e) => {
            d.fix("E004", "kumi.toml", e, format!("write kumi = \"{current}\" or \"^{current}\", or remove the line"));
            return false;
        }
    };
    let (file, raw) = pin;
    let req = match crate::self_update::VersionReq::parse(&raw) {
        Ok(r) => r,
        Err(e) => {
            d.fix(
                "E004",
                &file,
                e,
                format!("write a version like \"{current}\", \"^{current}\", \">={current}\" or \"{}.{}.x\"", current.major, current.minor),
            );
            return false;
        }
    };
    if req.matches(current) {
        return true;
    }
    let target = req.suggested_target();
    d.fix(
        "E026",
        &file,
        format!("this app pins kumi `{raw}`, and this kumi is {current}"),
        format!("run `kumi self-update --to {target}` to match this project, or update the pin in {file} to \"{current}\""),
    );
    false
}

fn accept_as(t: &toml::Table, reads: u32, d: &mut Diags) -> bool {
    match format_of(t) {
        Err(e) => d.fix("E004", "kumi.toml", e, format!("write format = {reads}, or remove the line: an app without it is format 1")),
        Ok(found) if found > reads => {
            let (msg, fix) = newer(found, reads);
            d.fix("E023", "kumi.toml", msg, fix);
        }
        Ok(found) if found < reads => d.fix(
            "E024",
            "kumi.toml",
            format!("this app is written in format {found}, and this kumi ({}) reads format {reads}", env!("CARGO_PKG_VERSION")),
            "run `kumi upgrade`: it rewrites kumi.toml and the specs to the new format and prints what it changed (`kumi upgrade --check` prints it without writing)",
        ),
        Ok(_) => return true,
    }
    false
}

/// What an upgrade does, worked out in memory before anything is written.
pub struct Plan {
    pub from: u32,
    pub to: u32,
    /// Per format step: what it is for, and the files it changed.
    pub steps: Vec<(&'static Step, Vec<String>)>,
    /// Per deprecation rewrite applied within the target format: the deprecation and files touched.
    pub deprecations: Vec<(&'static Deprecation, Vec<String>)>,
    /// Every file that ends up different: its path, its text before and its text after.
    pub changed: Vec<(String, String, String)>,
}

/// Run the steps from the app's format to `reads` on the app's files, in memory.
pub fn plan(files: &Files, steps: &'static [Step], reads: u32) -> Result<Plan, String> {
    plan_with(files, steps, DEPRECATIONS, reads)
}

/// Run format `steps` followed by non-breaking `deprecations` rewrites on `files`, in memory.
pub fn plan_with(files: &Files, steps: &'static [Step], deprecations: &'static [Deprecation], reads: u32) -> Result<Plan, String> {
    let table: toml::Table =
        files.app.text().parse().map_err(|e: toml::de::Error| format!("kumi.toml: not valid TOML: {}", e.to_string().trim().replace('\n', " | ")))?;
    let from = format_of(&table)?;
    if from > reads {
        let (msg, fix) = newer(from, reads);
        return Err(format!("{msg}\n  fix: {fix}"));
    }
    let internal = |what: String| format!("kumi: {what}. This is a fault in kumi, not in the app: please report it.");
    let mut now = files.clone();
    let mut done = Vec::new();
    for format in from..reads {
        let step = steps.iter().find(|s| s.from == format).ok_or_else(|| internal(format!("there is no upgrade step from format {format}")))?;
        if step.to != format + 1 {
            return Err(internal(format!("the upgrade step from format {format} goes to {}, not {}", step.to, format + 1)));
        }
        let before = now.clone();
        (step.run)(&mut now).map_err(|e| format!("the upgrade from format {} to {} stopped, and nothing was written:\n  {e}", step.from, step.to))?;
        for doc in now.all_toml() {
            doc.parsed().map_err(|e| internal(format!("the upgrade step from format {format} left a file that cannot be read ({e})")))?;
        }
        for body in &now.bodies {
            body.check_syntax().map_err(|e| internal(format!("the upgrade step from format {format} left an invalid body file ({e})")))?;
        }
        // What is in the new form already must be left alone.
        let mut again = now.clone();
        if (step.run)(&mut again).is_err() || again != now {
            return Err(internal(format!("the upgrade step from format {format} changes its own result when run again")));
        }
        let touched = before.all_texts().zip(now.all_texts()).filter(|((_, a), (_, b))| a != b).map(|((f, _), _)| f.to_string()).collect();
        done.push((step, touched));
    }
    let mut done_deprecations = Vec::new();
    for dep in deprecations {
        let before = now.clone();
        (dep.rewrite)(&mut now).map_err(|e| format!("deprecation rewrite [{}] stopped, and nothing was written:\n  {e}", dep.code))?;
        for doc in now.all_toml() {
            doc.parsed().map_err(|e| internal(format!("deprecation rewrite [{}] left a file that cannot be read ({e})", dep.code)))?;
        }
        for body in &now.bodies {
            body.check_syntax().map_err(|e| internal(format!("deprecation rewrite [{}] left an invalid body file ({e})", dep.code)))?;
        }
        let mut again = now.clone();
        if (dep.rewrite)(&mut again).is_err() || again != now {
            return Err(internal(format!("deprecation rewrite [{}] changes its own result when run again", dep.code)));
        }
        let touched: Vec<String> = before.all_texts().zip(now.all_texts()).filter(|((_, a), (_, b))| a != b).map(|((f, _), _)| f.to_string()).collect();
        if !touched.is_empty() {
            done_deprecations.push((dep, touched));
        }
    }
    if from < reads {
        // The number is written last, and by the upgrade itself: no step has to remember it.
        let value = reads.to_string();
        if now.app.set_value(&["format"], &value)? == 0 && !now.app.has(&["format"])? {
            // Directly under the app's name, where `kumi init` writes it.
            let name_end = now.app.find(&["name"])?.first().map(|f| f.value.end);
            let at = match name_end {
                Some(end) => now.app.next_line(end),
                None => 0,
            };
            now.app.text.insert_str(at, &format!("format = {value}\n"));
        }
        now.app.parsed().map_err(|e| internal(format!("writing the format number left kumi.toml unreadable ({e})")))?;
    }
    let changed = files
        .all_texts()
        .zip(now.all_texts())
        .filter(|((_, a), (_, b))| a != b)
        .map(|((f, a), (_, b))| (f.to_string(), a.to_string(), b.to_string()))
        .collect();
    Ok(Plan { from, to: reads, steps: done, deprecations: done_deprecations, changed })
}

/// Write what a plan changed. Each file is written beside its place and moved there, the
/// scripts first and `kumi.toml`, which holds the format number, last: an upgrade that is
/// cut off leaves an app that still says the old format, and running it again finishes it.
pub fn write(root: &Path, plan: &Plan) -> Result<(), String> {
    let mut order: Vec<&(String, String, String)> = plan.changed.iter().collect();
    order.sort_by_key(|(file, _, _)| file == "kumi.toml");
    for (file, _, after) in order {
        let to = root.join(file);
        let ext = to.extension().and_then(|e| e.to_str()).unwrap_or("tmp");
        let part = to.with_extension(format!("{ext}.upgrade"));
        std::fs::write(&part, after).and_then(|()| std::fs::rename(&part, &to)).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("{file}: cannot write: {e}")
        })?;
    }
    Ok(())
}

/// The lines that differ between two texts, as `- old` and `+ new`, in the order they stand.
pub fn line_diff(before: &str, after: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    // Longest common subsequence: the files are small.
    let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, String::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] > lcs[i + 1][j]) {
            out.push_str(&format!("    + {}\n", b[j]));
            j += 1;
        } else {
            out.push_str(&format!("    - {}\n", a[i]));
            i += 1;
        }
    }
    out
}

/// How `kumi upgrade` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeMode {
    Apply,
    /// Preview changes, write nothing, exit 1 when an upgrade is pending (for CI/scripts).
    Check,
    /// Preview changes, write nothing, exit 0.
    DryRun,
}

/// What `kumi upgrade` prints for a plan, and whether there was anything to do.
pub fn report(plan: &Plan, check: bool) -> String {
    report_mode(plan, if check { UpgradeMode::Check } else { UpgradeMode::Apply })
}

pub fn report_mode(plan: &Plan, mode: UpgradeMode) -> String {
    if plan.from == plan.to && plan.changed.is_empty() {
        return format!("kumi upgrade: nothing to do · this app is in format {}, which this kumi reads\n", plan.to);
    }
    let mut out = String::new();
    for (step, files) in &plan.steps {
        out.push_str(&format!("format {} → {}: {}\n", step.from, step.to, step.what));
        if files.is_empty() {
            out.push_str("  (nothing in this app to change)\n");
        }
        for f in files {
            out.push_str(&format!("  {f}\n"));
        }
    }
    for (dep, files) in &plan.deprecations {
        out.push_str(&format!("deprecation [{}] (since {}): {}\n", dep.code, dep.since, dep.what));
        for f in files {
            out.push_str(&format!("  {f}\n"));
        }
    }
    out.push('\n');
    for (file, before, after) in &plan.changed {
        out.push_str(&format!("  {file}\n{}", line_diff(before, after)));
    }
    let n = plan.changed.len();
    let files = format!("{n} file{}", if n == 1 { "" } else { "s" });
    let label = if plan.from == plan.to { format!("format {} deprecations", plan.to) } else { format!("format {} → {}", plan.from, plan.to) };
    out.push_str(&match mode {
        UpgradeMode::Check => {
            format!("kumi upgrade --check: {label} would change {files}; nothing was written. Run `kumi upgrade` to write it.\n")
        }
        UpgradeMode::DryRun => {
            format!("kumi upgrade --dry-run: {label} would change {files}; nothing was written. Run `kumi upgrade` to write it.\n")
        }
        UpgradeMode::Apply => format!("kumi upgrade: ok · {label} · {files} changed. Run `kumi test`.\n"),
    });
    out
}

/// `kumi upgrade [--check] [--dry-run]`.
/// `--check` writes nothing and exits 1 when there is something to upgrade; `--dry-run` writes
/// nothing and exits 0.
pub fn command(root: &Path, check: bool, dry_run: bool) -> i32 {
    let mode = if check {
        UpgradeMode::Check
    } else if dry_run {
        UpgradeMode::DryRun
    } else {
        UpgradeMode::Apply
    };
    run_mode_with(root, STEPS, DEPRECATIONS, FORMAT, mode)
}

#[cfg(test)]
fn run(root: &Path, steps: &'static [Step], reads: u32, check: bool) -> i32 {
    run_mode(root, steps, reads, if check { UpgradeMode::Check } else { UpgradeMode::Apply })
}

#[cfg(test)]
fn run_mode(root: &Path, steps: &'static [Step], reads: u32, mode: UpgradeMode) -> i32 {
    run_mode_with(root, steps, DEPRECATIONS, reads, mode)
}

fn run_mode_with(root: &Path, steps: &'static [Step], deprecations: &'static [Deprecation], reads: u32, mode: UpgradeMode) -> i32 {
    let planned = Files::load(root).and_then(|files| plan_with(&files, steps, deprecations, reads));
    let plan = match planned {
        Ok(p) => p,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 1;
        }
    };
    if mode == UpgradeMode::Apply
        && let Err(e) = write(root, &plan)
    {
        eprintln!(
            "kumi: {e}\n  fix: run `kumi upgrade` again once the file can be written; kumi.toml is written last, so the app still says format {}",
            plan.from
        );
        return 1;
    }
    print!("{}", report_mode(&plan, mode));
    if mode == UpgradeMode::Check && (plan.from != plan.to || !plan.changed.is_empty()) { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r#"# What the script is for.
kind = "action"   # one of action, page, job
route = "POST /notes"
actor = "user"

[input]
body = { type = "text", max = 100, trim = true }
note = { type = "text", optional = true }

[effects]
read = ["notes"]  # tables
write = ["notes"]

[query.insert]
sql = """
INSERT INTO notes (body) VALUES (:body)
"""
args = { body = "text" }
returns = "id"

[query.find]
sql = "SELECT id FROM notes WHERE id = :id"
returns = "one?"

[[example]]
name = "adds a note"
input = { body = "hello" }
ok = { id = 1 }

[[example]]
name = "refuses"
anonymous = true
err = "unauthorized"
"#;

    const APP: &str = "name = \"notes\"   # the app\nschema = \"schema.sql\"\nlogin = \"/login\"\n\n[fixtures]\nada = \"INSERT INTO users (id) VALUES (1)\"\n";

    fn doc(text: &str) -> Doc {
        Doc::new("spec.toml", text)
    }

    #[test]
    fn a_change_touches_the_key_or_value_it_names_and_nothing_else() {
        let mut d = doc(SPEC);
        // A key under a header, with the comment on its line.
        assert_eq!(d.rename_key(&["effects", "read"], "reads").unwrap(), 1);
        assert!(d.text().contains("reads = [\"notes\"]  # tables\nwrite = [\"notes\"]"), "{}", d.text());
        // One key in every table of a kind, and in every element of a list.
        assert_eq!(d.rename_key(&["query", "*", "returns"], "gives").unwrap(), 2);
        assert_eq!(d.rename_key(&["example", "*", "name"], "title").unwrap(), 2);
        assert_eq!(d.rename_key(&["example", "anonymous"], "signed_out").unwrap(), 1);
        // A key inside `{ ... }`, for every input field that has it.
        assert_eq!(d.rename_key(&["input", "*", "optional"], "may_be_missing").unwrap(), 1);
        // A table's own name, in its header.
        assert_eq!(d.rename_key(&["query", "find"], "lookup").unwrap(), 1);
        // A value, and a value by what it was.
        assert_eq!(d.set_value(&["actor"], "\"signed_in\"").unwrap(), 1);
        assert_eq!(d.map_values(&["query", "*", "gives"], |v| (v == "\"one?\"").then(|| "\"maybe\"".to_string())).unwrap(), 1);
        assert_eq!(d.values(&["query", "*", "gives"]).unwrap(), ["\"id\"", "\"maybe\""]);
        let want = SPEC
            .replace("read = [\"notes\"]  # tables", "reads = [\"notes\"]  # tables")
            .replace("returns = \"id\"", "gives = \"id\"")
            .replace("returns = \"one?\"", "gives = \"maybe\"")
            .replace("name = \"adds a note\"", "title = \"adds a note\"")
            .replace("name = \"refuses\"", "title = \"refuses\"")
            .replace("anonymous = true", "signed_out = true")
            .replace("optional = true", "may_be_missing = true")
            .replace("[query.find]", "[query.lookup]")
            .replace("actor = \"user\"", "actor = \"signed_in\"");
        assert_eq!(d.text(), want);
        // What is not there is not an error, and nothing changes.
        assert_eq!(d.rename_key(&["effects", "jobs"], "queues").unwrap(), 0);
        assert_eq!(d.set_value(&["redirect"], "\"/\"").unwrap(), 0);
        assert_eq!(d.text(), want);
        // A whole table under a header has no one value to replace.
        assert!(d.set_value(&["effects"], "{}").unwrap_err().contains("table under a header"));
        assert!(d.rename_key(&["query"], "sql").unwrap_err().contains("once in every header"));
        assert!(d.rename_key(&["example"], "case").unwrap_err().contains("once in every header"));
        assert!(d.rename_key(&["actor"], "who may").unwrap_err().contains("without quotes"));
    }

    #[test]
    fn a_key_is_removed_with_its_line_and_added_after_what_is_there() {
        let mut d = doc(SPEC);
        // Its own line: the line goes. A comment after the value stays.
        assert_eq!(d.remove(&["route"]).unwrap(), 1);
        assert_eq!(d.remove(&["kind"]).unwrap(), 1);
        assert!(d.text().starts_with("# What the script is for.\n# one of action, page, job\nactor = \"user\"\n"), "{}", d.text());
        // A value over several lines.
        assert_eq!(d.remove(&["query", "insert", "sql"]).unwrap(), 1);
        assert!(d.text().contains("[query.insert]\nargs = { body = \"text\" }\n"), "{}", d.text());
        // One of several inside `{ ... }`: first, middle, last, and the only one.
        assert_eq!(d.remove(&["input", "body", "max"]).unwrap(), 1);
        assert!(d.text().contains("body = { type = \"text\", trim = true }"), "{}", d.text());
        assert_eq!(d.remove(&["input", "body", "trim"]).unwrap(), 1);
        assert!(d.text().contains("body = { type = \"text\" }"), "{}", d.text());
        assert_eq!(d.remove(&["input", "note", "type"]).unwrap(), 1);
        assert!(d.text().contains("note = { optional = true }"), "{}", d.text());
        assert_eq!(d.remove(&["example", "ok", "id"]).unwrap(), 1);
        assert!(d.text().contains("ok = { }"), "{}", d.text());
        // Added to a table under a header, to every table of a kind, to `{ ... }`, to the top.
        assert_eq!(d.insert(&["effects"], "jobs", "[]").unwrap(), 1);
        assert!(d.text().contains("write = [\"notes\"]\njobs = []\n\n[query.insert]"), "{}", d.text());
        assert_eq!(d.insert(&["example"], "seed", "\"\"").unwrap(), 2);
        assert!(d.text().contains("ok = { }\nseed = \"\"\n\n[[example]]") && d.text().ends_with("err = \"unauthorized\"\nseed = \"\"\n"), "{}", d.text());
        assert_eq!(d.insert(&["input", "*"], "max", "50").unwrap(), 2);
        assert!(d.text().contains("body = { type = \"text\", max = 50 }\nnote = { optional = true, max = 50 }"), "{}", d.text());
        assert_eq!(d.insert(&["example", "ok"], "n", "1").unwrap(), 1);
        assert!(d.text().contains("ok = { n = 1 }"), "{}", d.text());
        assert_eq!(d.insert(&[], "doc", "\"Adds a note.\"").unwrap(), 1);
        assert!(d.text().contains("actor = \"user\"\ndoc = \"Adds a note.\"\n\n[input]"), "{}", d.text());
        // A table that has the key keeps it: nothing is added twice.
        let before = d.text().to_string();
        assert_eq!(d.insert(&["effects"], "jobs", "[\"x\"]").unwrap(), 0);
        assert_eq!(d.insert(&["example"], "seed", "\"x\"").unwrap(), 0);
        assert_eq!(d.insert(&["input", "*"], "max", "1").unwrap(), 0);
        assert_eq!(d.insert(&[], "doc", "\"x\"").unwrap(), 0);
        assert_eq!(d.text(), before);
        // Everything is still TOML, and a table with a header and nothing in it takes a key.
        d.parsed().unwrap();
        let mut empty = doc("kind = \"job\"\n\n[effects]\n\n[output]");
        assert_eq!(empty.insert(&["effects"], "read", "[]").unwrap(), 1);
        assert_eq!(empty.insert(&["output"], "n", "\"int\"").unwrap(), 1);
        assert_eq!(empty.text(), "kind = \"job\"\n\n[effects]\nread = []\n\n[output]\nn = \"int\"\n");
        let mut bare = doc("");
        assert_eq!(bare.insert(&[], "name", "\"x\"").unwrap(), 1);
        assert_eq!(bare.text(), "name = \"x\"\n");
    }

    // Two steps that exist for these tests only. They change real keys, to see the files of
    // a real app come through; neither change is planned.
    fn step_1(files: &mut Files) -> Result<(), String> {
        files.app.rename_key(&["login"], "sign_in")?;
        for spec in &mut files.specs {
            spec.map_values(&["actor"], |v| (v == "\"user\"").then(|| "\"signed_in\"".to_string()))?;
            spec.rename_key(&["effects", "read"], "reads")?;
        }
        Ok(())
    }

    fn step_2(files: &mut Files) -> Result<(), String> {
        for spec in &mut files.specs {
            if spec.values(&["kind"])? == ["\"job\""] {
                return Err(format!(
                    "{}: a job needs a `queue`, which only its author can name\n  fix: add queue = \"...\" to it and run `kumi upgrade` again",
                    spec.file
                ));
            }
            spec.remove(&["input", "*", "trim"])?;
            spec.insert(&["query", "*"], "timeout_ms", "1000")?;
        }
        Ok(())
    }

    fn broken(files: &mut Files) -> Result<(), String> {
        files.app.set_text(format!("{}x = 1\n", files.app.text()));
        Ok(())
    }

    static TEST_STEPS: &[Step] = &[
        Step { from: 1, to: 2, what: "`login` in kumi.toml is `sign_in`; actor \"user\" is \"signed_in\"; effects.read is effects.reads", run: step_1 },
        Step { from: 2, to: 3, what: "input fields are always trimmed; every query has a timeout", run: step_2 },
    ];

    fn app(name: &str, toml: &str, specs: &[(&str, &str)]) -> std::path::PathBuf {
        let root = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-upgrade-{}-{name}", std::process::id())));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("kumi.toml"), toml).unwrap();
        for (id, text) in specs {
            let dir = root.join("scripts").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("spec.toml"), text).unwrap();
            std::fs::write(dir.join("body.rs"), "// untouched\n").unwrap();
        }
        root
    }

    fn read(root: &Path, rel: &str) -> String {
        std::fs::read_to_string(root.join(rel)).unwrap()
    }

    #[test]
    fn an_app_is_taken_through_every_step_in_order_and_a_second_run_changes_nothing() {
        let root = app("chain", APP, &[("notes/add", SPEC), ("notes/list", "kind = \"page\"\nroute = \"GET /\"\nactor = \"anyone\"\n")]);
        let files = Files::load(&root).unwrap();
        assert_eq!(files.specs.iter().map(|d| d.file.as_str()).collect::<Vec<_>>(), ["scripts/notes/add/spec.toml", "scripts/notes/list/spec.toml"]);

        // `--check` says what would change and writes nothing.
        let planned = plan(&files, TEST_STEPS, 3).unwrap();
        assert_eq!((planned.from, planned.to), (1, 3));
        let said = report(&planned, true);
        assert!(said.contains("format 1 → 2: `login` in kumi.toml is `sign_in`"), "{said}");
        assert!(said.contains("format 2 → 3: input fields are always trimmed"), "{said}");
        assert!(said.contains("    - login = \"/login\"\n    + sign_in = \"/login\"\n"), "{said}");
        assert!(said.contains("    - actor = \"user\"\n    + actor = \"signed_in\"\n"), "{said}");
        assert!(said.contains("would change 2 files; nothing was written"), "{said}");
        // A spec no step had anything to change in is not listed and not written.
        assert!(!said.contains("notes/list"), "{said}");
        assert_eq!(run(&root, TEST_STEPS, 3, true), 1);
        assert_eq!(read(&root, "kumi.toml"), APP);
        assert_eq!(read(&root, "scripts/notes/add/spec.toml"), SPEC);

        // The upgrade writes it: both steps' changes, the format number under the name,
        // and every comment and line that no step named exactly as it was.
        assert_eq!(run(&root, TEST_STEPS, 3, false), 0);
        assert_eq!(read(&root, "kumi.toml"), APP.replace("login = ", "sign_in = ").replace("# the app\n", "# the app\nformat = 3\n"));
        let want = SPEC
            .replace("actor = \"user\"", "actor = \"signed_in\"")
            .replace("read = [\"notes\"]  # tables", "reads = [\"notes\"]  # tables")
            .replace(", trim = true", "")
            .replace("returns = \"id\"\n", "returns = \"id\"\ntimeout_ms = 1000\n")
            .replace("returns = \"one?\"\n", "returns = \"one?\"\ntimeout_ms = 1000\n");
        assert_eq!(read(&root, "scripts/notes/add/spec.toml"), want);
        assert_eq!(read(&root, "scripts/notes/list/spec.toml"), "kind = \"page\"\nroute = \"GET /\"\nactor = \"anyone\"\n");
        assert_eq!(read(&root, "scripts/notes/add/body.rs"), "// untouched\n");
        assert!(!root.join("kumi.toml.upgrade").exists() && !root.join("scripts/notes/add/spec.toml.upgrade").exists());

        // Again: nothing to do, by `--check` and without, and no file is touched.
        let again = plan(&Files::load(&root).unwrap(), TEST_STEPS, 3).unwrap();
        assert!(again.changed.is_empty() && again.steps.is_empty());
        assert!(report(&again, false).contains("nothing to do · this app is in format 3"));
        assert_eq!(run(&root, TEST_STEPS, 3, true), 0);
        assert_eq!(run(&root, TEST_STEPS, 3, false), 0);
        assert_eq!(read(&root, "scripts/notes/add/spec.toml"), want);

        // An app at the format in between takes the later step only.
        std::fs::write(root.join("kumi.toml"), "name = \"notes\"\nformat = 2 # was 1\n").unwrap();
        std::fs::write(root.join("scripts/notes/add/spec.toml"), SPEC).unwrap();
        let planned = plan(&Files::load(&root).unwrap(), TEST_STEPS, 3).unwrap();
        assert_eq!(planned.steps.len(), 1);
        assert_eq!(run(&root, TEST_STEPS, 3, false), 0);
        assert_eq!(read(&root, "kumi.toml"), "name = \"notes\"\nformat = 3 # was 1\n");
        let spec = read(&root, "scripts/notes/add/spec.toml");
        assert!(spec.contains("actor = \"user\"") && spec.contains("timeout_ms = 1000"), "{spec}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_upgrade_that_was_cut_off_is_finished_by_running_it_again() {
        // The specs were written, `kumi.toml` was not: the app still says format 1.
        let root = app("cut", APP, &[("notes/add", SPEC)]);
        let whole = plan(&Files::load(&root).unwrap(), TEST_STEPS, 3).unwrap();
        let spec_after = whole.changed.iter().find(|(f, _, _)| f.starts_with("scripts/")).unwrap().2.clone();
        std::fs::write(root.join("scripts/notes/add/spec.toml"), &spec_after).unwrap();
        assert_eq!(run(&root, TEST_STEPS, 3, false), 0);
        assert_eq!(read(&root, "scripts/notes/add/spec.toml"), spec_after);
        assert!(read(&root, "kumi.toml").contains("format = 3\n") && read(&root, "kumi.toml").contains("sign_in = "));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_step_that_cannot_finish_writes_nothing_and_says_what_to_do() {
        let job = "kind = \"job\"\n\n[input]\nid = { type = \"int\", trim = true }\n";
        let root = app("stop", APP, &[("billing/send", job), ("notes/add", SPEC)]);
        let e = plan(&Files::load(&root).unwrap(), TEST_STEPS, 3).err().unwrap();
        assert!(e.contains("from format 2 to 3 stopped, and nothing was written"), "{e}");
        assert!(e.contains("scripts/billing/send/spec.toml: a job needs a `queue`") && e.contains("fix: add queue"), "{e}");
        assert_eq!(run(&root, TEST_STEPS, 3, false), 1);
        // Not even the first step's changes: an app is in one format or the other.
        assert_eq!(read(&root, "kumi.toml"), APP);
        assert_eq!(read(&root, "scripts/notes/add/spec.toml"), SPEC);
        assert_eq!(read(&root, "scripts/billing/send/spec.toml"), job);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_faulty_step_is_caught_before_it_writes() {
        let root = app("faulty", APP, &[("notes/add", SPEC)]);
        let files = Files::load(&root).unwrap();
        // A step that changes its own result on a second run.
        static GROWS: &[Step] = &[Step { from: 1, to: 2, what: "adds a line every time", run: broken }];
        let e = plan(&files, GROWS, 2).err().unwrap();
        assert!(e.contains("changes its own result when run again") && e.contains("fault in kumi"), "{e}");
        // A step that is missing, and one that skips a format.
        let e = plan(&files, TEST_STEPS, 4).err().unwrap();
        assert!(e.contains("there is no upgrade step from format 3"), "{e}");
        static SKIPS: &[Step] = &[Step { from: 1, to: 3, what: "skips", run: step_1 }];
        assert!(plan(&files, SKIPS, 3).err().unwrap().contains("goes to 3, not 2"));
        // A step that leaves a file that is not TOML.
        fn garbles(files: &mut Files) -> Result<(), String> {
            files.specs[0].set_text("kind = \n".into());
            Ok(())
        }
        static GARBLES: &[Step] = &[Step { from: 1, to: 2, what: "garbles", run: garbles }];
        assert!(plan(&files, GARBLES, 2).err().unwrap().contains("left a file that cannot be read"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_format_an_app_names_is_read_or_refused_with_what_to_do() {
        let table = |text: &str| text.parse::<toml::Table>().unwrap();
        assert_eq!(format_of(&table("name = \"x\"")), Ok(1));
        assert_eq!(format_of(&table("format = 4")), Ok(4));
        for wrong in ["format = \"1\"", "format = 0", "format = -2", "format = 1.5", "format = 99999999999"] {
            assert!(format_of(&table(wrong)).is_err(), "{wrong}");
        }
        let said = |text: &str, reads: u32| {
            let mut d = Diags::default();
            let ok = accept_as(&table(text), reads, &mut d);
            assert_eq!(ok, d.list.is_empty());
            d.list.first().map(|x| (x.code, x.file.clone(), x.msg.clone(), x.fix.clone().unwrap_or_default()))
        };
        // The format this kumi reads, named or not.
        assert!(said("name = \"x\"", 1).is_none() && said("format = 1", 1).is_none() && said("format = 3", 3).is_none());
        // A newer one: what to install.
        let (code, file, msg, fix) = said("format = 3", 2).unwrap();
        assert_eq!((code, file.as_str()), ("E023", "kumi.toml"));
        assert!(msg.contains("written in format 3") && msg.contains("reads format 2"), "{msg}");
        assert!(fix.contains("install a newer kumi, one that reads format 3") && fix.contains("kumi version"), "{fix}");
        // An older one, also when the app names no format at all: `kumi upgrade`.
        for text in ["format = 1", "name = \"x\""] {
            let (code, _, msg, fix) = said(text, 2).unwrap();
            assert_eq!(code, "E024");
            assert!(msg.contains("written in format 1") && msg.contains("reads format 2"), "{msg}");
            assert!(fix.contains("run `kumi upgrade`") && fix.contains("kumi upgrade --check"), "{fix}");
        }
        assert_eq!(said("format = \"new\"", 1).unwrap().0, "E004");
        // An upgrade refuses a newer app the same way, and writes nothing.
        let root = app("newer", "name = \"notes\"\nformat = 9\n", &[]);
        let e = plan(&Files::load(&root).unwrap(), TEST_STEPS, 3).err().unwrap();
        assert!(e.contains("written in format 9") && e.contains("one that reads format 9"), "{e}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_steps_of_this_kumi_lead_to_its_format_one_at_a_time() {
        assert_eq!(STEPS.len() as u32, FORMAT - 1, "one step per format after the first");
        for (n, step) in STEPS.iter().enumerate() {
            assert_eq!((step.from, step.to), (n as u32 + 1, n as u32 + 2));
            assert!(!step.what.is_empty());
        }
    }

    #[test]
    fn only_the_lines_that_differ_are_shown() {
        assert_eq!(line_diff("a\nb\nc\n", "a\nB\nc\nd\n"), "    - b\n    + B\n    + d\n");
        assert_eq!(line_diff("a\n", "a\n"), "");
        assert_eq!(line_diff("a\nb\n", "b\n"), "    - a\n");
    }

    #[test]
    fn body_codemods_rewrite_code_only_and_leave_comments_and_strings_alone() {
        let src = r##"// cx.mail.send("comment") stays untouched
/* nested /* cx.mail.send("block") */ still untouched */
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let msg = "cx.mail.send(\"literal\") and Error::BadInput";
    let raw = r#"cx.mail.send("raw")"#;
    cx.mail.send("a@b.com", msg, raw);
    let _ = my_cx.mail.send("not_cx");
    if input.id < 0 {
        return Err(Error::BadInput);
    }
    Ok(Output { ok: true })
}
"##;
        let mut b = BodyDoc::new("scripts/notes/add/body.rs", src);
        assert_eq!(b.rename_method("cx.mail", "send", "queue").unwrap(), 1);
        assert_eq!(b.replace_call_path("Error::BadInput", "Error::Invalid(\"bad\".into())").unwrap(), 1);
        b.check_syntax().unwrap();
        let out = b.text();
        assert!(out.contains("// cx.mail.send(\"comment\") stays untouched"), "{out}");
        assert!(out.contains("/* nested /* cx.mail.send(\"block\") */ still untouched */"), "{out}");
        assert!(out.contains("let msg = \"cx.mail.send(\\\"literal\\\") and Error::BadInput\";"), "{out}");
        assert!(out.contains("let raw = r#\"cx.mail.send(\"raw\")\"#;"), "{out}");
        assert!(out.contains("cx.mail.queue(\"a@b.com\", msg, raw);"), "{out}");
        assert!(out.contains("my_cx.mail.send(\"not_cx\")"), "{out}");
        assert!(out.contains("Err(Error::Invalid(\"bad\".into()))"), "{out}");
    }

    #[test]
    fn upgrade_dry_run_and_body_codemod_step_work_end_to_end() {
        fn body_step(files: &mut Files) -> Result<(), String> {
            for b in &mut files.bodies {
                b.rename_method("cx.mail", "send", "queue")?;
            }
            Ok(())
        }
        static BODY_STEPS: &[Step] = &[Step { from: 1, to: 2, what: "cx.mail.send becomes cx.mail.queue", run: body_step }];
        let root = app("body-codemod", APP, &[("notes/add", SPEC)]);
        let body_before = "// keep cx.mail.send()\npub fn run(cx: &mut Cx, _i: Input) -> Result<Output, Error> {\n    cx.mail.send(\"a@b\", \"hi\", \"body\");\n    Ok(Output { id: 1 })\n}\n";
        std::fs::write(root.join("scripts/notes/add/body.rs"), body_before).unwrap();

        // --dry-run prints the diff, writes nothing, and exits 0.
        let planned = plan(&Files::load(&root).unwrap(), BODY_STEPS, 2).unwrap();
        let dry = report_mode(&planned, UpgradeMode::DryRun);
        assert!(dry.contains("scripts/notes/add/body.rs") && dry.contains("kumi upgrade --dry-run:") && dry.contains("+     cx.mail.queue("), "{dry}");
        assert_eq!(run_mode(&root, BODY_STEPS, 2, UpgradeMode::DryRun), 0);
        assert_eq!(read(&root, "scripts/notes/add/body.rs"), body_before);
        assert_eq!(read(&root, "kumi.toml"), APP);

        // Applying rewrites body.rs and bumps format in kumi.toml, and cleans up tempfiles.
        assert_eq!(run_mode(&root, BODY_STEPS, 2, UpgradeMode::Apply), 0);
        assert!(read(&root, "scripts/notes/add/body.rs").contains("cx.mail.queue("));
        assert!(read(&root, "scripts/notes/add/body.rs").contains("// keep cx.mail.send()"));
        assert!(read(&root, "kumi.toml").contains("format = 2\n"));
        assert!(!root.join("scripts/notes/add/body.rs.upgrade").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn version_pin_in_kumi_toml_and_dotfile_is_enforced() {
        let root = app("pin", "name = \"shop\"\nkumi = \"0.2.0\"\n", &[]);
        let t: toml::Table = read(&root, "kumi.toml").parse().unwrap();
        let v = |s| crate::self_update::SemVer::parse(s).unwrap();
        let mut d = Diags::default();
        assert!(accept_pin(&root, &t, v("0.2.0"), &mut d) && d.list.is_empty());

        let mut d = Diags::default();
        assert!(!accept_pin(&root, &t, v("0.1.0"), &mut d));
        assert_eq!(d.list[0].code, "E026");
        assert!(d.list[0].fix.as_deref().unwrap_or("").contains("kumi self-update --to 0.2.0"));

        // .kumi-version fallback when kumi.toml has no `kumi` key.
        std::fs::write(root.join("kumi.toml"), "name = \"shop\"\n").unwrap();
        std::fs::write(root.join(".kumi-version"), "^0.3.0\n").unwrap();
        let t: toml::Table = read(&root, "kumi.toml").parse().unwrap();
        let mut d = Diags::default();
        assert!(accept_pin(&root, &t, v("0.3.5"), &mut d));
        let mut d = Diags::default();
        assert!(!accept_pin(&root, &t, v("0.4.0"), &mut d));
        assert_eq!(d.list[0].code, "E026");
        assert_eq!(d.list[0].file, ".kumi-version");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn non_breaking_deprecations_warn_without_failing_and_upgrade_rewrites_idempotently() {
        fn check_old_login(files: &Files, d: &mut Diags) {
            if files.app.has(&["legacy_login"]).unwrap_or(false) {
                d.warn_fix("W001", "kumi.toml", "`legacy_login` is deprecated; use `login`", "run `kumi upgrade`");
            }
        }
        fn rewrite_old_login(files: &mut Files) -> Result<(), String> {
            files.app.rename_key(&["legacy_login"], "login")?;
            Ok(())
        }
        static DEPS: &[Deprecation] =
            &[Deprecation { code: "W001", since: "0.1.33", what: "legacy_login becomes login", check: check_old_login, rewrite: rewrite_old_login }];
        let root = app("dep-warn", "name = \"notes\"\nformat = 1\nlegacy_login = \"/signin\"\n", &[]);
        let files = Files::load(&root).unwrap();
        let mut d = Diags::default();
        check_deprecations_with(&files, DEPS, &mut d);
        assert!(d.ok(), "deprecation warning must not fail Diags::ok()");
        assert_eq!(d.warning_count(), 1);
        assert_eq!(d.list[0].code, "W001");

        // --check exits 1 without modifying files when a deprecation rewrite is pending.
        assert_eq!(run_mode_with(&root, &[], DEPS, 1, UpgradeMode::Check), 1);
        assert!(read(&root, "kumi.toml").contains("legacy_login = \"/signin\""));

        // Apply rewrites in place while keeping format = 1, and a second run is a no-op.
        assert_eq!(run_mode_with(&root, &[], DEPS, 1, UpgradeMode::Apply), 0);
        let after = read(&root, "kumi.toml");
        assert!(after.contains("login = \"/signin\"") && !after.contains("legacy_login") && after.contains("format = 1"), "{after}");
        assert_eq!(run_mode_with(&root, &[], DEPS, 1, UpgradeMode::Check), 0);

        let mut d2 = Diags::default();
        check_deprecations_with(&Files::load(&root).unwrap(), DEPS, &mut d2);
        assert_eq!(d2.warning_count(), 0);
        let _ = std::fs::remove_dir_all(root);
    }
}
