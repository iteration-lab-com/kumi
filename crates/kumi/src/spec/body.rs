//! The rules for `body.rs`, the one file of a script that is free-form Rust.
//!
//! Two things keep a body inside what its spec declares. The compiler: generated code puts
//! the body in a module of its own with no prelude, so the only names that exist there are
//! the ones listed for bodies (see `codegen::script_module`). And the rules in this file, for
//! what Rust gives a module no switch for: paths that start at `::`, `crate`, `super` or
//! `self`, attributes, items other than plain functions and data, loops without an end, and
//! recursion.
//!
//! The rules read tokens, so they are only as good as the split into tokens. `lex` accepts a
//! subset of Rust's token grammar and refuses a body it cannot split completely: there is no
//! input on which it guesses. For everything it accepts, the boundaries of strings, chars and
//! comments are where rustc puts them, so code cannot hide in something the rules take for
//! text. What it refuses on purpose: raw identifiers, identifiers and whitespace outside
//! ASCII, literal prefixes it does not know, and anything unterminated.
use crate::diag::Diags;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// An identifier or keyword, ASCII only. `_` is one too.
    Ident,
    /// `'a`
    Life,
    /// A string, byte string, C string, char or byte literal, raw or not.
    Lit,
    Num,
    /// One character of punctuation, or one of `::`, `->`, `=>`, `..`, `..=`, `...`.
    Punct,
}

#[derive(Debug, Clone, Copy)]
pub struct Tok<'a> {
    pub kind: Kind,
    pub s: &'a str,
    pub line: usize,
    /// Byte offset of the token in the source.
    pub at: usize,
}

#[derive(Debug)]
pub struct LexError {
    pub line: usize,
    pub msg: String,
    pub fix: &'static str,
}

fn fail<T>(line: usize, msg: impl Into<String>, fix: &'static str) -> Result<T, LexError> {
    Err(LexError { line, msg: msg.into(), fix })
}

fn ident_start(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphabetic()
}

fn ident_continue(c: u8) -> bool {
    c == b'_' || c.is_ascii_alphanumeric()
}

/// The end of a `"..."` literal whose opening quote is just before `i`. Only `\\` and `\"`
/// matter for where it ends, exactly as in rustc.
fn string_end(b: &[u8], mut i: usize, line: &mut usize) -> Result<usize, LexError> {
    let start = *line;
    loop {
        match b.get(i) {
            None => return fail(start, "a string literal that never ends", "close the string with `\"`"),
            Some(b'"') => return Ok(i + 1),
            Some(b'\\') => {
                if b.get(i + 1) == Some(&b'\n') {
                    *line += 1;
                }
                i += 2;
            }
            Some(b'\n') => {
                *line += 1;
                i += 1;
            }
            Some(_) => i += 1,
        }
    }
}

/// The end of a raw string. `i` is at the first `#` or at the opening quote.
fn raw_string_end(b: &[u8], mut i: usize, line: &mut usize) -> Result<usize, LexError> {
    let start = *line;
    let mut hashes = 0usize;
    while b.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if hashes > 255 || b.get(i) != Some(&b'"') {
        return fail(start, "`r#` that does not start a raw string", "write a raw string as r\"...\" or r#\"...\"#; raw identifiers (r#name) are not allowed");
    }
    i += 1;
    loop {
        match b.get(i) {
            None => return fail(start, "a raw string literal that never ends", "close it with `\"` followed by as many `#` as it opened with"),
            Some(b'"') if b[i + 1..].len() >= hashes && b[i + 1..i + 1 + hashes].iter().all(|c| *c == b'#') => return Ok(i + 1 + hashes),
            Some(b'\n') => {
                *line += 1;
                i += 1;
            }
            Some(_) => i += 1,
        }
    }
}

/// The end of a char or byte literal whose opening quote is at `i`, or None when what
/// follows the quote is not one well-formed character.
fn char_end(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    let c = src[i + 1..].chars().next()?;
    let mut j = i + 1 + c.len_utf8();
    if c == '\\' {
        match *b.get(j)? {
            b'n' | b'r' | b't' | b'\\' | b'0' | b'\'' | b'"' => j += 1,
            b'x' => {
                if !(b.get(j + 1)?.is_ascii_hexdigit() && b.get(j + 2)?.is_ascii_hexdigit()) {
                    return None;
                }
                j += 3;
            }
            b'u' => {
                if *b.get(j + 1)? != b'{' {
                    return None;
                }
                j += 2;
                let from = j;
                while b.get(j).is_some_and(|c| c.is_ascii_hexdigit() || *c == b'_') {
                    j += 1;
                }
                if j == from || j - from > 8 || *b.get(j)? != b'}' {
                    return None;
                }
                j += 1;
            }
            _ => return None,
        }
    } else if matches!(c, '\'' | '\n' | '\r' | '\t') {
        return None;
    }
    (*b.get(j)? == b'\'').then_some(j + 1)
}

/// Split a body into tokens, or say why it cannot be split.
pub fn lex(src: &str) -> Result<Vec<Tok<'_>>, LexError> {
    let b = src.as_bytes();
    let mut out: Vec<Tok> = Vec::with_capacity(b.len() / 4);
    let (mut i, mut line) = (0usize, 1usize);
    while i < b.len() {
        let (c, at, at_line) = (b[i], i, line);
        let kind = match c {
            b'\n' => {
                line += 1;
                i += 1;
                continue;
            }
            b' ' | b'\t' => {
                i += 1;
                continue;
            }
            b'\r' if b.get(i + 1) == Some(&b'\n') => {
                i += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                // Block comments nest.
                let mut depth = 1usize;
                i += 2;
                while depth > 0 {
                    match (b.get(i), b.get(i + 1)) {
                        (None, _) => return fail(at_line, "a block comment that never ends", "close every `/*` with `*/` (block comments nest)"),
                        (Some(b'/'), Some(b'*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some(b'*'), Some(b'/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        (Some(b'\n'), _) => {
                            line += 1;
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
                continue;
            }
            b'"' => {
                i = string_end(b, i + 1, &mut line)?;
                Kind::Lit
            }
            b'\'' => {
                if let Some(end) = char_end(src, i) {
                    i = end;
                    Kind::Lit
                } else if b.get(i + 1).is_some_and(|c| ident_start(*c)) {
                    i += 2;
                    while i < b.len() && ident_continue(b[i]) {
                        i += 1;
                    }
                    if matches!(b.get(i), Some(b'\'') | Some(b'#')) {
                        return fail(
                            at_line,
                            "a quote that starts neither one character nor a lifetime",
                            "a char literal holds one character ('a', '\\n', '\\u{e9}'); a lifetime is 'name",
                        );
                    }
                    Kind::Life
                } else {
                    return fail(
                        at_line,
                        "a quote that starts neither one character nor a lifetime",
                        "a char literal holds one character ('a', '\\n', '\\u{e9}'); a lifetime is 'name",
                    );
                }
            }
            b'0'..=b'9' => {
                // Everything alphanumeric after a digit belongs to the number (digits, base
                // prefix, exponent letter, suffix), so no literal prefix can start inside it.
                while i < b.len() && ident_continue(b[i]) {
                    i += 1;
                }
                if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
                    i += 1;
                    while i < b.len() && ident_continue(b[i]) {
                        i += 1;
                    }
                }
                // `1e-5`: in a decimal number the sign and the digits after `e` belong to it.
                let text = &b[at..i];
                let decimal = !(text.starts_with(b"0x") || text.starts_with(b"0b") || text.starts_with(b"0o"));
                let mantissa = &text[..text.len() - 1];
                if decimal
                    && matches!(text.last(), Some(b'e') | Some(b'E'))
                    && mantissa.iter().all(|c| c.is_ascii_digit() || *c == b'_' || *c == b'.')
                    && matches!(b.get(i), Some(b'+') | Some(b'-'))
                {
                    if !b.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
                        return fail(at_line, "a number whose exponent has no digits", "write the exponent out, as in 1e-5");
                    }
                    i += 1;
                    while i < b.len() && ident_continue(b[i]) {
                        i += 1;
                    }
                }
                Kind::Num
            }
            c if ident_start(c) => {
                while i < b.len() && ident_continue(b[i]) {
                    i += 1;
                }
                let word = &src[at..i];
                match b.get(i) {
                    Some(b'"') => match word {
                        "b" | "c" => {
                            i = string_end(b, i + 1, &mut line)?;
                            Kind::Lit
                        }
                        "r" | "br" | "cr" => {
                            i = raw_string_end(b, i, &mut line)?;
                            Kind::Lit
                        }
                        _ => {
                            return fail(
                                at_line,
                                format!("`{word}\"`: a string with an unknown prefix"),
                                "put a space between the word and the string, or use one of \"..\", r\"..\", b\"..\", br\"..\", c\"..\", cr\"..\"",
                            );
                        }
                    },
                    Some(b'#') => match word {
                        "r" | "br" | "cr" => {
                            i = raw_string_end(b, i, &mut line)?;
                            Kind::Lit
                        }
                        _ => return fail(at_line, format!("`{word}#`: a word directly followed by `#`"), "put a space before `#`"),
                    },
                    Some(b'\'') => match (word, char_end(src, i)) {
                        ("b", Some(end)) => {
                            i = end;
                            Kind::Lit
                        }
                        _ => {
                            return fail(
                                at_line,
                                format!("`{word}'`: a word directly followed by a quote"),
                                "put a space before the quote; a byte literal is b'a'",
                            );
                        }
                    },
                    _ => Kind::Ident,
                }
            }
            b'.' if b.get(i + 1) == Some(&b'.') => {
                i += if matches!(b.get(i + 2), Some(b'=') | Some(b'.')) { 3 } else { 2 };
                Kind::Punct
            }
            b':' if b.get(i + 1) == Some(&b':') => {
                i += 2;
                Kind::Punct
            }
            b'-' | b'=' if b.get(i + 1) == Some(&b'>') => {
                i += 2;
                Kind::Punct
            }
            b'#' if matches!(b.get(i + 1), Some(b'"') | Some(b'#')) => {
                return fail(at_line, "`#` directly followed by `\"` or `#`", "a raw string starts with r: r#\"...\"#");
            }
            b';' | b',' | b'.' | b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'@' | b'#' | b'?' | b':' | b'=' | b'!' | b'<' | b'>' | b'-' | b'&' | b'|'
            | b'+' | b'*' | b'/' | b'^' | b'%' => {
                i += 1;
                Kind::Punct
            }
            _ => {
                let ch = src[i..].chars().next().unwrap_or(' ');
                return if ch.is_ascii() {
                    fail(at_line, format!("the character {ch:?}, which is not part of Rust code a script may contain"), "remove it")
                } else {
                    fail(
                        at_line,
                        format!("the character {ch:?} outside a string or comment"),
                        "names and code are ASCII only; other characters belong inside string literals and comments",
                    )
                };
            }
        };
        // rustc reads a word that touches the end of a literal as that literal's suffix.
        if kind == Kind::Lit && b.get(i).is_some_and(|c| ident_start(*c)) {
            return fail(line, "a string or char literal directly followed by a word", "put a space after the literal");
        }
        out.push(Tok { kind, s: &src[at..i], line: at_line, at });
    }
    Ok(out)
}

/// Names of the standard library that every script body has without a path (`body_scope!`).
const IN_SCOPE: &[&str] = &["Ordering", "Reverse", "HashMap", "HashSet", "BTreeMap", "BTreeSet", "String", "Vec", "Option", "Result"];

/// Words a script body may not contain as code, and why.
const BANNED: &[(&str, &str)] = &[
    ("std", "a script reaches the outside world only through `cx`; collections and common types are already in scope"),
    ("core", "a script reaches the outside world only through `cx`"),
    ("alloc", "a script reaches the outside world only through `cx`"),
    ("proc_macro", "a script reaches the outside world only through `cx`"),
    ("kumi_rt", "the runtime is used through `cx` and the generated types only"),
    ("crate", "a script cannot call into other scripts or generated code; copy the few lines you need"),
    ("super", "a script cannot call into other scripts or generated code; copy the few lines you need"),
    ("use", "only named helper imports are allowed at the top of body.rs, e.g. `use helpers::money::total;`"),
    ("mod", "a script is one file"),
    ("unsafe", "unsafe code is not allowed in scripts"),
    ("extern", "foreign code is not allowed in scripts"),
    ("static", "scripts hold no global state; keep state in the database"),
    ("trait", "scripts do not define traits; write plain functions"),
    ("dyn", "trait objects are not allowed; take `&impl Fn(..)` or a concrete type"),
    ("async", "a script runs to completion inside one transaction; there is nothing to await"),
    ("await", "a script runs to completion inside one transaction; there is nothing to await"),
    ("loop", "unbounded loops are not allowed; iterate over a collection or a bounded range (`for _ in 0..N`)"),
    ("while", "unbounded loops are not allowed; iterate over a collection or a bounded range (`for _ in 0..N`)"),
    ("repeat_with", "an iterator that never ends is not allowed; iterate over a collection or a range with an end"),
    ("successors", "an iterator that never ends is not allowed; iterate over a collection or a range with an end"),
    ("from_fn", "an iterator that never ends is not allowed; iterate over a collection or a range with an end"),
    ("as_ptr", "where a value lies in memory is different in every run; use the value or a reference to it"),
    ("as_mut_ptr", "where a value lies in memory is different in every run; use the value or a reference to it"),
    ("as_ptr_range", "where a value lies in memory is different in every run; use the value or a reference to it"),
    ("as_mut_ptr_range", "where a value lies in memory is different in every run; use the value or a reference to it"),
    ("macro_rules", "scripts do not define macros"),
    ("macro", "scripts do not define macros"),
    ("include", "scripts cannot read files"),
    ("include_str", "scripts cannot read files"),
    ("include_bytes", "scripts cannot read files"),
    ("env", "scripts cannot read the environment"),
    ("option_env", "scripts cannot read the environment"),
    ("cfg", "a script is the same code in tests and in production; remove the condition"),
    ("cfg_attr", "a script is the same code in tests and in production; remove the condition"),
    ("println", "scripts do not print; return data or declare an error"),
    ("eprintln", "scripts do not print; return data or declare an error"),
    ("print", "scripts do not print; return data or declare an error"),
    ("eprint", "scripts do not print; return data or declare an error"),
    ("dbg", "scripts do not print; return data or declare an error"),
    ("panic", "a script must not panic; declare an error in [errors] and return it"),
    ("unwrap", "a script must not panic; handle the None/Err case and return a declared error"),
    ("expect", "a script must not panic; handle the None/Err case and return a declared error"),
    ("unwrap_err", "a script must not panic; match on the result instead"),
    ("expect_err", "a script must not panic; match on the result instead"),
    ("todo", "a script must not panic; finish the code path"),
    ("unimplemented", "a script must not panic; finish the code path"),
    ("unreachable", "a script must not panic; return a declared error instead"),
    ("assert", "a script must not panic; return a declared error instead"),
    ("assert_eq", "a script must not panic; return a declared error instead"),
    ("assert_ne", "a script must not panic; return a declared error instead"),
    ("debug_assert", "a script must not panic; return a declared error instead"),
    ("debug_assert_eq", "a script must not panic; return a declared error instead"),
    ("debug_assert_ne", "a script must not panic; return a declared error instead"),
];

/// A body larger than this is refused unread. It bounds the time the checks below can take.
const MAX_BYTES: usize = 256 * 1024;
/// Standalone `helpers/*_test.rs` unit-test files are never compiled into `kumi build`, so
/// allow larger fixture/parity test tables (up to 4 MB) while keeping a safety bound.
const MAX_TEST_BYTES: usize = 4 * 1024 * 1024;

/// The macros a body may call.
pub const MACROS: &[&str] = &["format", "vec", "matches"];
/// The traits a body may derive on its own types.
pub const DERIVES: &[&str] = &["Debug", "Clone", "Copy", "PartialEq", "Eq", "PartialOrd", "Ord", "Hash", "Default"];
/// The lints a body may switch off with `#[allow(...)]`. None of them guards a rule.
pub const LINTS: &[&str] = &[
    "dead_code",
    "unused_variables",
    "unused_mut",
    "unused_assignments",
    "unused_parens",
    "unused_braces",
    "non_snake_case",
    "non_camel_case_types",
    "non_upper_case_globals",
];

const ATTR_FIX: &str = "allowed: #[derive(..)] of Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default; #[default] on an enum variant; #[inline]; #[allow(..)] of dead_code, unused_variables, unused_mut, unused_assignments, unused_parens, unused_braces, non_snake_case, non_camel_case_types, non_upper_case_globals or a clippy lint; and doc comments";
const TOP_FIX: &str = "a body holds `pub fn run`, private helper functions, `const` items, and its own `struct`, `enum`, `type` and `impl` items";
const RANGE_FIX: &str =
    "give the range an end (`0..n`); `v[i..]` and `v.get(i..)` are fine because a slice ends where its collection ends, and so is `(1..).contains(&n)`";
/// Methods of the standard collections and strings that take a range as bounds. An open-ended
/// range handed to one of them ends where the collection ends.
const RANGE_METHODS: &[&str] = &["get", "get_mut", "drain", "range", "range_mut", "replace_range", "splice", "copy_within", "extend_from_within"];
const RECURSION_FIX: &str = "a script must finish in bounded time and stack: use `for` over a collection or a range with an end. If the functions only share a name with a variable, field or method, rename one of them";

struct Checker<'a> {
    src: &'a str,
    file: &'a str,
    t: Vec<Tok<'a>>,
    /// For an opening or closing bracket, the index of its partner.
    partner: Vec<usize>,
    said: BTreeSet<String>,
    /// True only when checking `helpers/*_test.rs`: allows `#[test]` and `assert!`/`assert_eq!`/`assert_ne!`.
    allow_test: bool,
    /// True when checking `helpers/*.rs`: allows `use helpers::<other>::...;` imports across helper modules.
    allow_helper_use: bool,
    /// Top-level `use` and alias `as` tokens, and names that might denote functions.
    import_tokens: BTreeSet<usize>,
    imported: BTreeSet<&'a str>,
}

fn is_keyword(s: &str) -> bool {
    static SORTED: OnceLock<Vec<&'static str>> = OnceLock::new();
    let sorted = SORTED.get_or_init(|| {
        let mut v = super::KEYWORDS.to_vec();
        v.sort_unstable();
        v
    });
    sorted.binary_search(&s).is_ok()
}

/// Why `word` may not appear as code, if it may not.
fn banned(word: &str) -> Option<&'static str> {
    static SORTED: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    let sorted = SORTED.get_or_init(|| {
        let mut v = BANNED.to_vec();
        v.sort_unstable();
        v
    });
    sorted.binary_search_by(|(w, _)| (*w).cmp(word)).ok().map(|i| sorted[i].1)
}

/// Does this format string hold a `{..:..p}`, the pointer format?
fn prints_an_address(lit: &str) -> bool {
    let b = lit.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' && b.get(i + 1) == Some(&b'{') {
            i += 2;
        } else if b[i] == b'{' {
            let end = lit[i..].find('}').map_or(b.len(), |n| i + n);
            if lit[i + 1..end].split_once(':').is_some_and(|(_, how)| how.ends_with('p')) {
                return true;
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    false
}

impl<'a> Checker<'a> {
    fn report(&mut self, d: &mut Diags, at: usize, msg: String, fix: &str) {
        if self.said.insert(msg.clone()) {
            let line = self.t.get(at).map_or(1, |t| t.line);
            d.fix("E010", &format!("{}:{line}", self.file), msg, fix);
        }
    }

    fn is(&self, i: usize, s: &str) -> bool {
        self.t.get(i).is_some_and(|t| t.s == s && t.kind != Kind::Lit)
    }

    fn ident(&self, i: usize) -> Option<&'a str> {
        self.t.get(i).filter(|t| t.kind == Kind::Ident).map(|t| t.s)
    }

    /// A name: an identifier that is not a keyword.
    fn name(&self, i: usize) -> Option<&'a str> {
        self.ident(i).filter(|s| !is_keyword(s) && *s != "_")
    }

    /// Can the token at `i` be the last token of an expression?
    fn ends_value(&self, i: usize) -> bool {
        let Some(t) = self.t.get(i) else { return false };
        match t.kind {
            Kind::Ident => !is_keyword(t.s) || matches!(t.s, "self" | "Self" | "true" | "false"),
            Kind::Num | Kind::Lit => true,
            Kind::Punct => matches!(t.s, ")" | "]" | "?"),
            Kind::Life => false,
        }
    }

    /// Skip a `<...>` group that opens at `i`. Parentheses and brackets inside are skipped
    /// whole. None when it does not close before a brace or a semicolon.
    fn skip_angles(&self, mut i: usize) -> Option<usize> {
        let mut depth = 0usize;
        while let Some(t) = self.t.get(i) {
            match (t.kind, t.s) {
                (Kind::Punct, "<") => depth += 1,
                (Kind::Punct, ">") => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                (Kind::Punct, "(" | "[") => i = self.partner[i],
                (Kind::Punct, "{" | "}" | ";" | ")" | "]") => return None,
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// From just after an item's keyword and name, find the `{` that opens its body: the
    /// first brace outside parentheses, brackets and angle brackets.
    fn body_open(&self, mut i: usize) -> Option<usize> {
        let mut angles = 0usize;
        while let Some(t) = self.t.get(i) {
            if t.kind == Kind::Punct {
                match t.s {
                    "(" | "[" => i = self.partner[i],
                    "<" => angles += 1,
                    ">" => angles = angles.checked_sub(1)?,
                    "{" => return (angles == 0).then_some(i),
                    ";" | ")" | "]" | "}" => return None,
                    _ => {}
                }
            }
            i += 1;
        }
        None
    }

    /// The last token of the `struct`, `enum`, `type` or `const` item whose keyword is at `i`.
    fn data_item_end(&self, i: usize) -> Option<usize> {
        let braces_end_it = matches!(self.t[i].s, "struct" | "enum");
        let mut j = i + 1;
        while let Some(t) = self.t.get(j) {
            if t.kind == Kind::Punct {
                match t.s {
                    "(" | "[" => j = self.partner[j],
                    "{" if braces_end_it => return Some(self.partner[j]),
                    "{" => j = self.partner[j],
                    ";" => return Some(j),
                    ")" | "]" | "}" => return None,
                    _ => {}
                }
            }
            j += 1;
        }
        None
    }
}

/// Apply every rule to one body. `generated` holds the type names the generated code defines
/// for this script. Returns whether the body has `pub fn run` at its top level.
pub fn check<'a>(src: &'a str, file: &'a str, generated: &[String], d: &mut Diags) -> bool {
    check_with(src, file, generated, false, false, d).0
}

/// Apply the body rules to a `helpers/<name>.rs` file (allowing `use helpers::<other>::...;`
/// while keeping the same pure sandbox).
pub fn check_helper<'a>(src: &'a str, file: &'a str, d: &mut Diags) {
    let _ = check_with(src, file, &[], false, true, d);
}

/// A function that can call itself through functions of other helper files, however they are
/// written there: `super::other::f`, `helpers::other::f`, `other::f` or `f` after a `use`.
/// Each file alone is checked by the body rules; this follows the calls between them.
/// `helpers`: the files' names and texts. Returns the way around, as `file::function`s, the
/// first one again at the end.
pub fn recursion_across(helpers: &[(String, String)]) -> Option<Vec<String>> {
    type Node<'a> = (&'a str, &'a str);
    let files: Vec<(&str, Vec<Tok>)> = helpers.iter().filter_map(|(stem, src)| Some((stem.as_str(), lex(src).ok()?))).collect();
    let functions = |t: &[Tok<'_>]| (1..t.len()).filter(|&i| t[i - 1].s == "fn" && t[i].kind == Kind::Ident).collect::<Vec<usize>>();
    let known: BTreeMap<&str, BTreeSet<&str>> = files.iter().map(|(stem, t)| (*stem, functions(t).into_iter().map(|i| t[i].s).collect())).collect();
    let mut calls: BTreeMap<Node, BTreeSet<Node>> = BTreeMap::new();
    for (stem, t) in &files {
        let s = |i: usize| t.get(i).map_or("", |t| t.s);
        // What `use` brings in: another file under a name of its own, or one of its functions.
        let mut brought: BTreeMap<&str, (&str, Option<&str>)> = BTreeMap::new();
        for i in (0..t.len()).filter(|&i| s(i) == "use" && matches!(s(i + 1), "super" | "helpers") && s(i + 2) == "::") {
            let end = (i..t.len()).find(|&k| s(k) == ";").unwrap_or(t.len());
            // The file the names stand under, and how many braces were open when it was named.
            let (mut under, mut depth) = (None::<(&str, usize)>, 0);
            for k in i + 3..end {
                match s(k) {
                    "{" => depth += 1,
                    "}" => {
                        depth -= 1;
                        under = under.filter(|(_, at)| *at < depth || (*at == depth && s(k + 1) != ","));
                    }
                    "," => under = under.filter(|(_, at)| *at < depth),
                    "*" => {
                        if let Some((file, _)) = under {
                            brought.extend(known[file].iter().map(|f| (*f, (file, Some(*f)))));
                        }
                    }
                    word if s(k - 1) != "as" => {
                        let called = if s(k + 1) == "as" { s(k + 2) } else { word };
                        match under {
                            None => {
                                if let Some((file, _)) = known.get_key_value(word) {
                                    under = Some((*file, depth));
                                    brought.insert(called, (*file, None));
                                }
                            }
                            Some((file, _)) if known[file].contains(word) => {
                                brought.insert(called, (file, Some(word)));
                            }
                            Some(_) => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        let own = &known[stem];
        for at in functions(t) {
            // The function's own braces: a `;` before any is a function without a body.
            let Some(open) = (at..t.len()).find(|&k| matches!(s(k), "{" | ";")).filter(|&k| s(k) == "{") else { continue };
            let mut depth = 0usize;
            let out = calls.entry((*stem, t[at].s)).or_default();
            for (k, tok) in t.iter().enumerate().skip(open) {
                match tok.s {
                    "{" => depth += 1,
                    "}" => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    word if tok.kind == Kind::Ident && s(k - 1) != "." => {
                        let before = if s(k - 1) == "::" { s(k - 2) } else { "" };
                        let found = if matches!(before, "super" | "helpers") {
                            None // the file's name; its function comes next
                        } else if !before.is_empty() {
                            let file = match matches!(s(k.saturating_sub(4)), "super" | "helpers") && s(k.saturating_sub(3)) == "::" {
                                true => known.get_key_value(before).map(|(f, _)| *f),
                                false => brought.get(before).filter(|(_, f)| f.is_none()).map(|(file, _)| *file),
                            };
                            file.filter(|f| known[f].contains(word)).map(|f| (f, word))
                        } else if !matches!(s(k + 1), "(" | "::") {
                            None
                        } else if own.contains(word) {
                            Some((*stem, word))
                        } else {
                            brought.get(word).and_then(|(file, f)| Some((*file, (*f)?)))
                        };
                        out.extend(found);
                    }
                    _ => {}
                }
            }
        }
    }
    // The shortest way from a function back to itself.
    for start in calls.keys() {
        let mut from: BTreeMap<Node, Node> = BTreeMap::new();
        let mut next = std::collections::VecDeque::from([*start]);
        while let Some(at) = next.pop_front() {
            for to in calls.get(&at).into_iter().flatten() {
                if to == start {
                    let mut way = vec![*start, at];
                    while way[way.len() - 1] != *start {
                        way.push(from[&way[way.len() - 1]]);
                    }
                    way.reverse();
                    // A way that stays in its file is for the file's own check to report.
                    if way.iter().any(|(file, _)| *file != start.0) {
                        return Some(way.iter().map(|(file, f)| format!("{file}::{f}")).collect());
                    }
                } else if !from.contains_key(to) {
                    from.insert(*to, at);
                    next.push_back(*to);
                }
            }
        }
    }
    None
}

/// Apply the body rules to a `helpers/*_test.rs` unit-test file (allowing `#[test]` and
/// `assert!`/`assert_eq!`/`assert_ne!`, while keeping the same pure sandbox). Returns the
/// top-level test function names (`#[test] fn <name>()` or `pub fn test_<name>()`).
pub fn check_helper_test<'a>(src: &'a str, file: &'a str, d: &mut Diags) -> Vec<String> {
    check_with(src, file, &[], true, true, d).1
}

fn check_with<'a>(src: &'a str, file: &'a str, generated: &[String], allow_test: bool, allow_helper_use: bool, d: &mut Diags) -> (bool, Vec<String>) {
    let limit = if allow_test { MAX_TEST_BYTES } else { MAX_BYTES };
    if src.len() > limit {
        d.fix(
            "E010",
            file,
            format!("{} is larger than {} KB", if allow_test { "helper test file" } else { "body.rs" }, limit / 1024),
            if allow_test {
                "split large test tables across multiple helpers/*_test.rs files (each up to 4 MB)"
            } else {
                "a script handles one request; move data into the database and split the work into more scripts"
            },
        );
        return (true, Vec::new());
    }
    let t = match lex(src) {
        Ok(t) => t,
        Err(e) => {
            d.fix("E010", &format!("{file}:{}", e.line), format!("body.rs contains {}", e.msg), e.fix);
            // Not readable, so nothing more can be said about it; do not also report a missing `run`.
            return (true, Vec::new());
        }
    };
    // Brackets pair up, or nothing below can rely on nesting.
    let mut partner = vec![usize::MAX; t.len()];
    let mut open: Vec<usize> = Vec::new();
    for (i, tok) in t.iter().enumerate() {
        if tok.kind != Kind::Punct {
            continue;
        }
        match tok.s {
            "(" | "[" | "{" => open.push(i),
            ")" | "]" | "}" => {
                let want = match tok.s {
                    ")" => "(",
                    "]" => "[",
                    _ => "{",
                };
                match open.pop() {
                    Some(o) if t[o].s == want => {
                        partner[o] = i;
                        partner[i] = o;
                    }
                    _ => {
                        d.fix("E010", &format!("{file}:{}", tok.line), format!("body.rs contains a `{}` that closes nothing", tok.s), "balance the brackets");
                        return (true, Vec::new());
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(o) = open.pop() {
        d.fix("E010", &format!("{file}:{}", t[o].line), format!("body.rs contains a `{}` that is never closed", t[o].s), "balance the brackets");
        return (true, Vec::new());
    }
    let mut c =
        Checker { src, file, t, partner, said: BTreeSet::new(), allow_test, allow_helper_use, import_tokens: BTreeSet::new(), imported: BTreeSet::new() };
    // Most bodies have no attributes, types or `impl` blocks: one look says which rules have work.
    let (mut attributes, mut impls, mut types, mut ranges) = (false, false, false, false);
    for t in &c.t {
        match (t.kind, t.s) {
            (Kind::Punct, "#") => attributes = true,
            (Kind::Punct, "..") => ranges = true,
            (Kind::Ident, "impl") => impls = true,
            (Kind::Ident, "struct" | "enum" | "type") => types = true,
            _ => {}
        }
    }
    if attributes {
        c.attributes(d);
    }
    let has_run = c.top_level(d);
    c.words(d);
    let fns = c.functions(d);
    // The body's own types: structs and enums, and those plus aliases.
    let named = |c: &Checker<'a>, kinds: &[&str]| -> BTreeSet<&'a str> {
        if !types {
            return BTreeSet::new();
        }
        (0..c.t.len()).filter(|i| c.ident(*i).is_some_and(|w| kinds.contains(&w))).filter_map(|i| c.name(i + 1)).collect()
    };
    let (nominal, own) = (named(&c, &["struct", "enum"]), named(&c, &["struct", "enum", "type"]));
    let blocks = if impls { c.impls(d, &nominal) } else { Vec::new() };
    if ranges {
        c.ranges(d, &fns);
    }
    let shadowed = c.recursion(d, &fns, &blocks, &own);
    c.function_casts(d, &fns, &nominal, &shadowed);
    if types {
        c.types(d, generated);
    }
    c.dropped_queries(d);
    let test_fns = if allow_test {
        let mut names = Vec::new();
        let mut depth = 0usize;
        let mut saw_test_attr = false;
        let mut i = 0;
        while i < c.t.len() {
            let tok = c.t[i];
            if depth == 0 && tok.kind == Kind::Punct && tok.s == "#" && c.is(i + 1, "[") {
                let end = c.partner[i + 1];
                if end == i + 3 && c.ident(i + 2) == Some("test") {
                    saw_test_attr = true;
                }
                i = end + 1;
                continue;
            }
            if depth == 0 && tok.kind == Kind::Ident && tok.s == "fn" {
                if let Some(name) = c.name(i + 1)
                    && (saw_test_attr || name.starts_with("test_"))
                    && !names.iter().any(|n| n == name)
                {
                    names.push(name.to_string());
                }
                saw_test_attr = false;
            } else if depth == 0 && tok.kind == Kind::Ident && tok.s != "pub" {
                saw_test_attr = false;
            }
            if tok.kind == Kind::Punct && tok.s == "{" {
                depth += 1;
            } else if tok.kind == Kind::Punct && tok.s == "}" {
                depth = depth.saturating_sub(1);
            }
            i += 1;
        }
        names
    } else {
        Vec::new()
    };
    (has_run, test_fns)
}

struct Func<'a> {
    name: &'a str,
    /// Index of the name token.
    at: usize,
    /// The braces of the body.
    open: usize,
    close: usize,
}

impl<'a> Checker<'a> {
    /// `#[...]`: a short list is allowed, everything else is refused, `#![...]` included.
    fn attributes(&mut self, d: &mut Diags) {
        for i in 0..self.t.len() {
            if !self.is(i, "#") {
                continue;
            }
            if self.is(i + 1, "!") {
                self.report(d, i, "an inner attribute (`#![..]`) is not allowed in a script body".into(), ATTR_FIX);
                continue;
            }
            if !self.is(i + 1, "[") {
                self.report(d, i, "a `#` that does not start an attribute is not allowed in a script body".into(), ATTR_FIX);
                continue;
            }
            let (from, to) = (i + 2, self.partner[i + 1]);
            let name = self.ident(from).unwrap_or("");
            let args: Vec<Tok> = self.t[(from + 1).min(to)..to].to_vec();
            // `(a, b::c, d)` as a list of paths, or None when it is anything else.
            let list = || -> Option<Vec<Vec<&str>>> {
                let inner = match args.as_slice() {
                    [first, inner @ .., last] if first.s == "(" && last.s == ")" => inner,
                    _ => return None,
                };
                let mut items = Vec::new();
                for part in inner.split(|t| t.s == ",") {
                    let mut path = Vec::new();
                    for (k, t) in part.iter().enumerate() {
                        match (k % 2, t.kind, t.s) {
                            (0, Kind::Ident, s) => path.push(s),
                            (1, Kind::Punct, "::") => {}
                            _ => return None,
                        }
                    }
                    if part.len() % 2 == 0 && !part.is_empty() {
                        return None;
                    }
                    if !path.is_empty() {
                        items.push(path);
                    }
                }
                Some(items)
            };
            let ok = match name {
                "test" if self.allow_test => args.is_empty(),
                "default" => args.is_empty(),
                "inline" => args.is_empty() || list().is_some_and(|l| matches!(l.as_slice(), [one] if matches!(one.as_slice(), ["always"] | ["never"]))),
                "derive" => list().is_some_and(|l| !l.is_empty() && l.iter().all(|p| matches!(p.as_slice(), [one] if DERIVES.contains(one)))),
                "allow" => list().is_some_and(|l| {
                    !l.is_empty()
                        && l.iter().all(|p| match p.as_slice() {
                            [one] => LINTS.contains(one),
                            ["clippy", _] => true,
                            _ => false,
                        })
                }),
                _ => false,
            };
            if !ok {
                let text = &self.src[self.t[i].at..self.t[to].at + 1];
                let shown: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                self.report(d, i, format!("the attribute `{shown}` is not allowed in a script body"), ATTR_FIX);
            }
        }
    }

    /// `helper as usize`: a function cast to a number is where the function lies in memory,
    /// which differs from run to run. What stands before the `as` is a function when it is
    /// one of the body's own (by name, as everywhere in these rules), the last part of a path
    /// in lower case (`Vec::new`, `i64::abs`; constants are in capitals, variants start with
    /// one), a name with its types spelled out (`drop::<i64>`), or something that builds a
    /// value: `Some`, `Ok`, `Err`, a struct of the body's own.
    fn function_casts(&mut self, d: &mut Diags, fns: &[Func<'a>], nominal: &BTreeSet<&'a str>, shadowed: &BTreeSet<usize>) {
        for i in 1..self.t.len() {
            if !self.is(i, "as") || self.import_tokens.contains(&i) {
                continue;
            }
            let before = self.t[i - 1];
            let after = |sep: &str| i >= 2 && self.is(i - 2, sep);
            let function = match before.kind {
                Kind::Ident if after(".") => false,
                Kind::Ident if after("::") => before.s.starts_with(|c: char| c.is_ascii_lowercase()),
                // `<Line as Default>::default()` names a trait, it casts nothing.
                // A local variable, parameter, `for` binding, or closure parameter shadows any outer fn.
                Kind::Ident => {
                    !after("<")
                        && !shadowed.contains(&(i - 1))
                        && (fns.iter().any(|f| f.name == before.s)
                            || nominal.contains(before.s)
                            || self.imported.contains(before.s)
                            || matches!(before.s, "Some" | "Ok" | "Err"))
                }
                // `name::<T> as`: walk back to the `<` this `>` closes.
                Kind::Punct if before.s == ">" => {
                    let (mut depth, mut j) = (0usize, i - 1);
                    loop {
                        match self.t[j].s {
                            ">" if self.t[j].kind == Kind::Punct => depth += 1,
                            "<" if self.t[j].kind == Kind::Punct => depth -= 1,
                            _ => {}
                        }
                        if depth == 0 || j == 0 {
                            break;
                        }
                        j -= 1;
                    }
                    depth == 0 && j > 0 && self.is(j - 1, "::")
                }
                _ => false,
            };
            if function {
                self.report(
                    d,
                    i,
                    "a function cast to a number (`name as usize`) is not allowed in a script body".into(),
                    "call the function; where it lies in memory is different in every run. If a variable shares its name with a function, rename one of them",
                );
            }
        }
    }

    /// Banned words, macros outside the short list, and paths that start somewhere a body
    /// has no business starting.
    fn words(&mut self, d: &mut Diags) {
        for i in 0..self.t.len() {
            let tok = self.t[i];
            if tok.kind == Kind::Punct {
                if tok.s == "::" && !(i > 0 && (self.t[i - 1].kind == Kind::Ident || self.is(i - 1, ">"))) {
                    self.report(
                        d,
                        i,
                        "a path that starts with `::` is not allowed in a script body".into(),
                        "everything a script may use is already in scope by its plain name",
                    );
                }
                if tok.s == "..." {
                    self.report(d, i, "`...` is not allowed in a script body".into(), "an inclusive range is written `a..=b`");
                }
                continue;
            }
            if tok.kind != Kind::Ident {
                continue;
            }
            let test_assert =
                self.allow_test && matches!(tok.s, "assert" | "assert_eq" | "assert_ne" | "panic" | "unwrap" | "expect" | "unwrap_err" | "expect_err");
            let helper_use = self.allow_helper_use
                && tok.s == "use"
                && matches!(self.ident(i + 1), Some("helpers" | "super" | "types"))
                && self.is(i + 2, "::")
                && (self.ident(i + 3).is_some_and(|n| n != "super") || self.is(i + 3, "{") || self.is(i + 3, "*"));
            let helper_super = self.allow_helper_use && tok.s == "super" && self.is(i + 1, "::") && self.ident(i + 2).is_some_and(|n| n != "super");
            // Bare bindings and fields are harmless. Keep paths, macros, attributes
            // and `extern crate alloc` subject to the same sandbox checks.
            let local = matches!(tok.s, "core" | "env" | "alloc" | "cfg" | "todo")
                && !self.is(i + 1, "::")
                && (!self.is(i + 1, "!") || self.is(i + 2, "="))
                && !(i > 0 && (self.is(i - 1, "::") || self.is(i - 1, "crate")));
            if !test_assert
                && !helper_use
                && !helper_super
                && !local
                && !(tok.s == "use" && self.import_tokens.contains(&i))
                && let Some(why) = banned(tok.s)
            {
                // A path into the standard library to something that needs no path here.
                let path: Vec<&str> = (i..).step_by(2).map_while(|at| self.ident(at).filter(|_| at == i || self.is(at - 1, "::"))).take(4).collect();
                let short = path.iter().position(|name| IN_SCOPE.contains(name)).filter(|_| tok.s == "std").map(|at| path[at..].join("::"));
                let refused = |what: &str| {
                    let scope = if self.allow_helper_use { "script body or helper" } else { "script body" };
                    format!("`{what}` is not allowed in a {scope}")
                };
                match (path.as_slice(), short) {
                    (_, Some(short)) => self.report(d, i, refused(&path.join("::")), &format!("write `{short}`: it is in scope as it is")),
                    (["std", "cmp", name @ ("min" | "max")], _) => {
                        self.report(d, i, refused(&path.join("::")), &format!("write it as a method: `a.{name}(b)`"))
                    }
                    _ => self.report(d, i, refused(tok.s), why),
                }
                continue;
            }
            match tok.s {
                "self" if self.is(i + 1, "::") => {
                    self.report(d, i, "`self::` is not allowed in a script body".into(), "call a helper by its plain name");
                }
                "union" if self.ident(i + 1).is_some() => {
                    self.report(d, i, "`union` is not allowed in a script body".into(), "use a struct or an enum");
                }
                // `.cycle()` makes an iterator that never ends; a variable or field of that name is fine.
                "cycle" if i > 0 && (self.is(i - 1, "::") || (self.is(i - 1, ".") && (self.is(i + 1, "(") || self.is(i + 1, "::")))) => {
                    self.report(
                        d,
                        i,
                        "`cycle` is not allowed in a script body as a method call".into(),
                        "an iterator that never ends is not allowed; iterate over a collection or a range with an end. A variable or field named `cycle` is fine",
                    );
                }
                // `.leak()` / `T::leak` leaks memory for `'static`; a local variable, field, or `helpers::leak` module path is fine.
                "leak"
                    if i > 0
                        && ((self.is(i - 1, ".") && (self.is(i + 1, "(") || self.is(i + 1, "::")))
                            || (self.is(i - 1, "::") && !self.is(i + 1, "::") && !(i >= 2 && matches!(self.ident(i - 2), Some("helpers" | "super"))))) =>
                {
                    self.report(
                        d,
                        i,
                        "`leak` is not allowed in a script body as a method or function call".into(),
                        "a script must not leak memory; let values go out of scope. A variable, field, or helper module named `leak` is fine",
                    );
                }
                "repeat" if !(i > 0 && self.is(i - 1, ".")) && (self.is(i + 1, "(") || self.is(i + 1, "::") || (i > 0 && self.is(i - 1, "::"))) => {
                    self.report(
                        d,
                        i,
                        "`repeat` as a function is not allowed in a script body".into(),
                        "an iterator that never ends is not allowed; `text.repeat(n)` on a string or slice, or a variable/field named `repeat`, is fine",
                    );
                }
                "fn" if self.name(i + 1).is_none() => {
                    self.report(
                        d,
                        i,
                        "a function pointer type (`fn(..)`) is not allowed in a script body".into(),
                        "take `impl Fn(..) -> ..` instead: a helper must be called by its name, so that recursion can be ruled out",
                    );
                }
                // `HashMap::from(..)`, also as `HashMap::<K, V>::from(..)`. The standard library
                // has it only for maps with its own hasher, whose order differs per process.
                "HashMap" | "HashSet" if self.is(i + 1, "::") => {
                    let after = if self.is(i + 2, "<") { self.skip_angles(i + 2).filter(|j| self.is(*j, "::")).map(|j| j + 1) } else { Some(i + 2) };
                    if after.is_some_and(|j| self.is(j, "from")) {
                        self.report(
                            d,
                            i,
                            format!("`{}::from(..)` is not available in a script body", tok.s),
                            "collect instead: `[(k, v), ..].into_iter().collect()`, with the type on the `let`; or start from `new()` and insert",
                        );
                    }
                }
                // A raw pointer shows where a value lies in memory, which differs from run to run.
                // (`*const T`, `*mut T`, `&raw const x`, `&raw mut x`.)
                "const" | "mut" if i > 0 && (self.is(i - 1, "*") || self.is(i - 1, "raw")) => {
                    self.report(
                        d,
                        i,
                        "a raw pointer is not allowed in a script body".into(),
                        "use the value or a reference to it; where a value lies in memory is different in every run",
                    );
                }
                "pub" if self.is(i + 1, "(") => {
                    self.report(
                        d,
                        i,
                        "`pub(..)` is not allowed in a script body".into(),
                        "only `run` needs `pub`; everything else in body.rs is private to it",
                    );
                }
                _ => {}
            }
            // `format!("{:p}", &x)` prints where `x` lies in memory.
            if tok.s == "format" && self.is(i + 1, "!") && self.t.get(i + 3).is_some_and(|t| t.kind == Kind::Lit && prints_an_address(t.s)) {
                self.report(
                    d,
                    i + 3,
                    "`{:p}` in `format!` is not allowed in a script body".into(),
                    "print the value (`{}` or `{:?}`); where a value lies in memory is different in every run",
                );
            }
            // name!(..), name![..], name!{..}: a macro call. `a != b` and `if !a` are not.
            if self.is(i + 1, "!") && !self.is(i + 2, "=") && !is_keyword(tok.s) {
                let qualified = i > 0 && self.is(i - 1, "::");
                let allowed = MACROS.contains(&tok.s) || (self.allow_test && matches!(tok.s, "assert" | "assert_eq" | "assert_ne" | "panic"));
                if !allowed || qualified || !(self.is(i + 2, "(") || self.is(i + 2, "[") || self.is(i + 2, "{")) {
                    self.report(
                        d,
                        i,
                        format!("the macro `{}!` is not allowed in a script body", tok.s),
                        "the macros a script may call are format!, vec! and matches!",
                    );
                }
            }
        }
    }

    /// Match the interpreter's named imports, including grouped names and aliases.
    /// No glob, module alias or re-export can change the rest of the body's scope.
    fn script_import(&mut self, i: usize) -> Option<usize> {
        if !self.is(i + 1, "helpers") || !self.is(i + 2, "::") || self.name(i + 3).is_none() || !self.is(i + 4, "::") {
            return None;
        }
        let group = self.is(i + 5, "{");
        let mut j = if group { i + 6 } else { i + 5 };
        loop {
            let mut local = self.name(j)?;
            j += 1;
            if self.is(j, "as") {
                self.import_tokens.insert(j);
                local = self.name(j + 1)?;
                j += 2;
            }
            self.imported.insert(local);
            if !group || !self.is(j, ",") {
                break;
            }
            j += 1;
            if self.is(j, "}") {
                break;
            }
        }
        if group {
            if !self.is(j, "}") {
                return None;
            }
            j += 1;
        }
        if !self.is(j, ";") {
            return None;
        }
        self.import_tokens.insert(i);
        Some(j)
    }

    /// At the top level of the file only a few kinds of item may stand. Returns whether one
    /// of them is `pub fn run`.
    fn top_level(&mut self, d: &mut Diags) -> bool {
        let mut has_run = false;
        let mut i = 0;
        while i < self.t.len() {
            while self.is(i, "#") && self.is(i + 1, "[") {
                i = self.partner[i + 1] + 1;
            }
            let public = self.is(i, "pub");
            if public {
                i += 1;
                if self.is(i, "(") {
                    // `pub(..)` is reported with the words.
                    return has_run;
                }
            }
            let Some(word) = self.ident(i) else {
                if i < self.t.len() {
                    self.report(d, i, format!("`{}` at the top level of body.rs is not the start of anything a script may define", self.t[i].s), TOP_FIX);
                }
                return has_run;
            };
            let end = match word {
                "fn" => {
                    has_run |= public && self.is(i + 1, "run");
                    self.name(i + 1).and_then(|_| self.body_open(i + 2)).map(|o| self.partner[o])
                }
                "const" if self.is(i + 1, "fn") => self.name(i + 2).and_then(|_| self.body_open(i + 3)).map(|o| self.partner[o]),
                "impl" => self.body_open(i + 1).map(|o| self.partner[o]),
                "const" | "struct" | "enum" | "type" => self.data_item_end(i),
                "use" if !public && !self.allow_helper_use => self.script_import(i),
                "use" if self.allow_helper_use && matches!(self.ident(i + 1), Some("helpers" | "super" | "types")) && self.is(i + 2, "::") => {
                    self.data_item_end(i)
                }
                _ => {
                    // A banned word has its own, better message.
                    if banned(word).is_none() {
                        self.report(d, i, format!("`{word}` at the top level of body.rs is not the start of anything a script may define"), TOP_FIX);
                    }
                    return has_run;
                }
            };
            match end {
                Some(e) => i = e + 1,
                None if word == "use" && !self.allow_helper_use => return has_run, // Reported by words().
                None => {
                    self.report(d, i, format!("the `{word}` item is not written in a form a script body may use"), TOP_FIX);
                    return has_run;
                }
            }
        }
        has_run
    }

    /// Every `fn` item, wherever it stands, with the braces of its body.
    fn functions(&mut self, d: &mut Diags) -> Vec<Func<'a>> {
        let mut fns = Vec::new();
        for i in 0..self.t.len() {
            if self.ident(i) != Some("fn") {
                continue;
            }
            // `fn` without a name is reported with the words.
            let Some(name) = self.name(i + 1) else { continue };
            match self.body_open(i + 2) {
                Some(open) => fns.push(Func { name, at: i + 1, open, close: self.partner[open] }),
                None => self.report(
                    d,
                    i,
                    format!("the function `{name}` has no body, or braces inside its signature"),
                    "write it as `fn name(args) -> Type { .. }`, without braces before the body",
                ),
            }
        }
        fns
    }

    /// `impl` blocks: only for a struct or enum the body defines itself, and never a trait.
    /// Returns the braces and receiver type of each block.
    fn impls(&mut self, d: &mut Diags, own: &BTreeSet<&str>) -> Vec<(usize, usize, &'a str)> {
        let mut blocks = Vec::new();
        for i in 0..self.t.len() {
            if self.ident(i) != Some("impl") {
                continue;
            }
            let prev = i.checked_sub(1).map(|p| self.t[p]);
            let item = match prev {
                None => true,
                Some(p) if p.kind == Kind::Punct && matches!(p.s, "}" | ";" | "]" | "{") => true,
                Some(p) if p.kind == Kind::Life => false,
                Some(p) if matches!(p.s, ":" | "->" | "&" | "(" | "[" | "," | "<" | "=" | "mut" | "+") => false,
                Some(_) => {
                    self.report(d, i, "`impl` in this position is not allowed in a script body".into(), TOP_FIX);
                    continue;
                }
            };
            if !item {
                continue;
            }
            let Some(open) = self.body_open(i + 1) else {
                self.report(
                    d,
                    i,
                    "an `impl` block that is not written in a form a script body may use".into(),
                    "write `impl Name { fn .. }` for a struct or enum defined in body.rs",
                );
                continue;
            };
            if (i + 1..open).any(|k| self.ident(k) == Some("for") || self.is(k, "!")) {
                self.report(
                    d,
                    i,
                    "implementing a trait (`impl .. for ..`) is not allowed in a script body".into(),
                    "derive what you need with #[derive(Debug, Clone, PartialEq, ..)]; anything else is a plain function",
                );
                continue;
            }
            let ty = if self.is(i + 1, "<") { self.skip_angles(i + 1) } else { Some(i + 1) };
            let target = ty.and_then(|k| self.name(k).map(|n| (k, n)));
            match target {
                Some((k, n)) if own.contains(n) && !self.is(k + 1, "::") => blocks.push((open, self.partner[open], n)),
                _ => {
                    let what = target.map_or("that type".to_string(), |(_, n)| format!("`{n}`"));
                    self.report(
                        d,
                        i,
                        format!("an `impl` block for {what} is not allowed: a script body may only add methods to a struct or enum it defines itself"),
                        "write a plain helper function that takes the value as an argument",
                    );
                }
            }
        }
        blocks
    }

    /// `a..` with no end is an iterator that never finishes. It is fine only as the whole
    /// index of a slice, `v[a..]`, and to ask whether it holds a value.
    fn ranges(&mut self, d: &mut Diags, fns: &[Func]) {
        for i in 0..self.t.len() {
            if !self.is(i, "..") || i == 0 {
                continue;
            }
            // Something stands before it, so it has a start; `}` counts, for `{ 0 }..`.
            if !(self.ends_value(i - 1) || self.is(i - 1, "}") || self.is(i - 1, ">")) {
                continue;
            }
            let has_end = self.t.get(i + 1).is_some_and(|n| match n.kind {
                Kind::Ident => !is_keyword(n.s) || matches!(n.s, "self" | "Self" | "true" | "false"),
                Kind::Num | Kind::Lit => true,
                Kind::Punct => matches!(n.s, "(" | "-" | "!" | "*" | "&" | "<"),
                Kind::Life => false,
            });
            if has_end {
                continue;
            }
            // The bracket the range stands in, if nothing but its start stands before it there.
            let mut k = i;
            let mut opener = None;
            while k > 0 {
                k -= 1;
                let t = self.t[k];
                if t.kind != Kind::Punct {
                    continue;
                }
                match t.s {
                    ")" | "]" | "}" => k = self.partner[k],
                    "[" | "(" => {
                        opener = Some(k);
                        break;
                    }
                    "{" | "," | ";" => break,
                    _ => {}
                }
            }
            let bounded_by_collection = opener.is_some_and(|o| {
                if self.is(o, "[") {
                    // `v[a..]`: the whole index of a slice. `[a..]` after a value is an index;
                    // anywhere else it is an array holding a range.
                    self.partner[o] == i + 1 && o > 0 && self.ends_value(o - 1)
                } else {
                    // `v.get(a..)`: the first argument of a standard method that takes bounds,
                    // unless the body has a function of that name.
                    (self.is(i + 1, ")") || self.is(i + 1, ","))
                        && o > 1
                        && self.is(o - 2, ".")
                        && self.ident(o - 1).is_some_and(|m| RANGE_METHODS.contains(&m) && !fns.iter().any(|f| f.name == m))
                }
            });
            // `(a..).contains(&n)` only compares. The parentheses are the range's own: after a
            // name they are a call, which could go through what it is given.
            let only_asked = opener.is_some_and(|o| {
                self.is(o, "(")
                    && self.partner[o] == i + 1
                    && !(o > 0 && (self.ends_value(o - 1) || self.is(o - 1, ">")))
                    && self.is(i + 2, ".")
                    && self.ident(i + 3) == Some("contains")
                    && self.is(i + 4, "(")
            });
            if !bounded_by_collection && !only_asked {
                self.report(d, i, "an open-ended range (`a..`) is not allowed in a script body: as an iterator it never ends".into(), RANGE_FIX);
            }
        }
    }

    /// No function in the body may reach itself. A function refers to another when the
    /// other's name appears in its body, which covers calls and passing it as a value.
    /// Returns token positions inside function bodies where an identifier is shadowed by a
    /// parameter, `let` binding, `for` binding, or closure parameter.
    fn recursion(&mut self, d: &mut Diags, fns: &[Func<'a>], impl_bodies: &[(usize, usize, &'a str)], own: &BTreeSet<&str>) -> BTreeSet<usize> {
        let mut shadowed_tokens: BTreeSet<usize> = BTreeSet::new();
        // A method is a function inside an `impl` block: only those can be called with a dot.
        let owner = |at| impl_bodies.iter().find(|(o, c, _)| *o < at && at < *c).map(|(_, _, name)| *name);
        let mut names: BTreeMap<&str, BTreeSet<Option<&str>>> = BTreeMap::new();
        for f in fns {
            names.entry(f.name).or_default().insert(owner(f.at));
        }
        // Resolve direct self.field calls from named struct fields. When the receiver
        // is unknown retain all possible methods, so indirect cycles still fail.
        let mut fields = BTreeMap::new();
        if !impl_bodies.is_empty() {
            for i in 0..self.t.len() {
                if self.is(i, "struct")
                    && self.is(i + 2, "{")
                    && let Some(ty) = self.name(i + 1)
                {
                    for j in i + 3..self.partner[i + 2] {
                        if self.is(j + 1, ":")
                            && let (Some(field), Some(target)) = (self.name(j), self.name(j + 2))
                            && own.contains(target)
                        {
                            fields.insert((ty, field), target);
                        }
                    }
                }
            }
        }
        let mut edges = BTreeMap::<_, BTreeSet<_>>::new();
        for f in fns {
            let receiver = owner(f.at);
            let out = edges.entry((receiver, f.name)).or_default();
            // Function parameter names shadow any outer function of the same name throughout `f`.
            let mut shadowed: Vec<Vec<&str>> = vec![Vec::new()];
            if let Some(p_open) = (f.at..f.open).find(|&i| self.is(i, "(")) {
                let mut depth = 0usize;
                for j in p_open..f.open {
                    if self.is(j, "(") {
                        depth += 1;
                    } else if self.is(j, ")") {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            break;
                        }
                    } else if depth == 1
                        && self.is(j + 1, ":")
                        && !self.is(j + 2, ":")
                        && let Some(p) = self.ident(j)
                        && p != "mut"
                        && p != "self"
                    {
                        shadowed[0].push(p);
                    }
                }
            }
            let mut pending_let: Vec<(&str, usize, usize, usize)> = Vec::new();
            let mut closure_scopes: Vec<(usize, usize, usize)> = Vec::new();
            let mut pending_block_params: Vec<&str> = Vec::new();
            let mut closure_param_end: Option<usize> = None;
            let (mut parens, mut brackets) = (0usize, 0usize);
            for k in f.open + 1..f.close {
                if let Some(end) = closure_param_end {
                    if k <= end {
                        continue;
                    }
                    closure_param_end = None;
                }
                if self.is(k, "{") {
                    shadowed.push(std::mem::take(&mut pending_block_params));
                    continue;
                }
                if self.is(k, "}") {
                    while closure_scopes.last().is_some_and(|&(d, _, _)| d == shadowed.len()) {
                        closure_scopes.pop();
                        if shadowed.len() > 1 {
                            shadowed.pop();
                        }
                    }
                    if shadowed.len() > 1 {
                        shadowed.pop();
                    }
                    let depth = shadowed.len();
                    pending_let.retain(|&(_, d, _, _)| d <= depth);
                    continue;
                }
                if self.is(k, "(") {
                    parens += 1;
                    continue;
                }
                if self.is(k, ")") {
                    parens = parens.saturating_sub(1);
                    while closure_scopes.last().is_some_and(|&(d, p, b)| d == shadowed.len() && b == brackets && p > parens) {
                        closure_scopes.pop();
                        if shadowed.len() > 1 {
                            shadowed.pop();
                        }
                    }
                    continue;
                }
                if self.is(k, "[") {
                    brackets += 1;
                    continue;
                }
                if self.is(k, "]") {
                    brackets = brackets.saturating_sub(1);
                    while closure_scopes.last().is_some_and(|&(d, p, b)| d == shadowed.len() && p == parens && b > brackets) {
                        closure_scopes.pop();
                        if shadowed.len() > 1 {
                            shadowed.pop();
                        }
                    }
                    continue;
                }
                if self.is(k, ";") {
                    let cur = (shadowed.len(), parens, brackets);
                    while closure_scopes.last().is_some_and(|&c| c == cur) {
                        closure_scopes.pop();
                        if shadowed.len() > 1 {
                            shadowed.pop();
                        }
                    }
                    let cur = (shadowed.len(), parens, brackets);
                    while pending_let.last().is_some_and(|&(_, d, p, b)| (d, p, b) == cur)
                        && let Some((name, _, _, _)) = pending_let.pop()
                        && let Some(top) = shadowed.last_mut()
                    {
                        top.push(name);
                    }
                    continue;
                }
                if self.is(k, ",") {
                    let cur = (shadowed.len(), parens, brackets);
                    while closure_scopes.last().is_some_and(|&c| c == cur) {
                        closure_scopes.pop();
                        if shadowed.len() > 1 {
                            shadowed.pop();
                        }
                    }
                    continue;
                }
                if self.is(k, "|")
                    && (k == f.open + 1 || matches!(self.t[k - 1].s, "(" | "," | "=" | "{" | ";" | "return" | "=>" | "move" | "[" | ":" | ".." | "..="))
                    && let Some((end_bar, cparams)) = self.closure_params(k, f.close)
                {
                    if !cparams.is_empty() {
                        if self.is(end_bar + 1, "{") {
                            pending_block_params = cparams;
                        } else {
                            shadowed.push(cparams);
                            closure_scopes.push((shadowed.len(), parens, brackets));
                        }
                    }
                    closure_param_end = Some(end_bar);
                    continue;
                }
                if self.is(k, "for")
                    && let Some(in_at) = (k + 1..f.close).find(|&i| self.is(i, "in") || self.is(i, "{"))
                    && self.is(in_at, "in")
                {
                    for (pos, var) in self.pat_bindings(k + 1, in_at) {
                        shadowed_tokens.insert(pos);
                        pending_block_params.push(var);
                    }
                    continue;
                }
                if self.is(k, "let") {
                    let is_cond_let = self.is(k - 1, "if") || self.is(k - 1, "&&") || self.is(k - 1, "while");
                    if let Some(eq_at) = (k + 1..f.close).find(|&i| self.is(i, "=") || self.is(i, ";") || self.is(i, "{"))
                        && self.is(eq_at, "=")
                    {
                        // Stop before a type annotation `: Type` at top level of a `let` pattern.
                        let mut pat_end = eq_at;
                        let (mut d_p, mut d_b, mut d_c) = (0usize, 0usize, 0usize);
                        for (i, tok) in self.t.iter().enumerate().take(eq_at).skip(k + 1) {
                            match tok.s {
                                "(" => d_p += 1,
                                ")" => d_p = d_p.saturating_sub(1),
                                "[" => d_b += 1,
                                "]" => d_b = d_b.saturating_sub(1),
                                "{" => d_c += 1,
                                "}" => d_c = d_c.saturating_sub(1),
                                ":" if d_p == 0 && d_b == 0 && d_c == 0 => {
                                    pat_end = i;
                                    break;
                                }
                                _ => {}
                            }
                        }
                        for (pos, name) in self.pat_bindings(k + 1, pat_end) {
                            shadowed_tokens.insert(pos);
                            if is_cond_let {
                                pending_block_params.push(name);
                            } else {
                                pending_let.push((name, shadowed.len(), parens, brackets));
                            }
                        }
                        continue;
                    }
                }
                // Match arm pattern: `Some(run) => ...` or `Ok(mut run) => { ... }`.
                if self.is(k, "=>") {
                    let mut arm_start = k;
                    while arm_start > f.open + 1 {
                        let prev = self.t[arm_start - 1].s;
                        if matches!(prev, "{" | "," | ";") {
                            break;
                        }
                        arm_start -= 1;
                    }
                    let pat_end = (arm_start..k).find(|&i| self.is(i, "if")).unwrap_or(k);
                    let bindings = self.pat_bindings(arm_start, pat_end);
                    if !bindings.is_empty() {
                        let names_here: Vec<&str> = bindings.iter().map(|&(_, n)| n).collect();
                        if self.is(k + 1, "{") {
                            pending_block_params.extend(names_here);
                        } else {
                            shadowed.push(names_here);
                            closure_scopes.push((shadowed.len(), parens, brackets));
                        }
                    }
                    continue;
                }
                if shadowed_tokens.contains(&k) {
                    continue;
                }
                let Some(word) = self.ident(k) else { continue };
                let is_shadowed = shadowed.iter().any(|scope| scope.contains(&word));
                if is_shadowed {
                    shadowed_tokens.insert(k);
                }
                let Some(targets) = names.get(word) else { continue };
                if self.is(k - 1, ".") {
                    if !self.is(k + 1, "(") && !self.is(k + 1, "::") {
                        continue;
                    }
                    let known = if self.is(k - 2, "self") {
                        receiver
                    } else if k >= 4 && self.is(k - 4, "self") && self.is(k - 3, ".") {
                        // An alias has no impl under its own name. Preserve the
                        // conservative edges when we cannot resolve its target.
                        receiver.and_then(|ty| fields.get(&(ty, self.t[k - 2].s)).copied()).filter(|&ty| targets.contains(&Some(ty)))
                    } else {
                        None
                    };
                    for &target in targets {
                        if target.is_some() && (known.is_none() || target == known) {
                            out.insert((target, word));
                        }
                    }
                } else if self.is(k - 1, "::") {
                    let target = match self.ident(k - 2) {
                        Some("Self") => receiver,
                        Some(q) if own.contains(q) && targets.contains(&Some(q)) => Some(q),
                        // A type alias can name another local type's method.
                        Some(q) if own.contains(q) => {
                            for &target in targets.iter().filter(|ty| ty.is_some()) {
                                out.insert((target, word));
                            }
                            continue;
                        }
                        Some("self" | "super" | "crate") => None,
                        Some(_) => continue,
                        None => {
                            for &target in targets {
                                out.insert((target, word));
                            }
                            continue;
                        }
                    };
                    out.insert((target, word));
                } else if !is_shadowed && !self.is(k + 1, ":") {
                    out.insert((None, word));
                }
            }
        }
        for f in fns {
            if let Some(cycle) = Self::way_back((owner(f.at), f.name), &edges) {
                let msg = if cycle.len() == 1 {
                    format!("the function `{}` can call itself: recursion is not allowed in a script body", f.name)
                } else {
                    format!(
                        "the function `{}` can call itself through {}: recursion is not allowed in a script body",
                        f.name,
                        cycle[1..].iter().map(|(_, n)| format!("`{n}`")).collect::<Vec<_>>().join(" and ")
                    )
                };
                self.report(d, f.at, msg, RECURSION_FIX);
                return shadowed_tokens;
            }
        }
        shadowed_tokens
    }

    /// Collect variable bindings `(token_index, name)` from a Rust pattern slice `from..to`.
    /// Skips keywords, wildcards, type/enum/variant paths (`Foo::Bar`), and struct field labels (`field: pat`).
    fn pat_bindings(&self, from: usize, to: usize) -> Vec<(usize, &'a str)> {
        let mut out = Vec::new();
        for i in from..to {
            let Some(w) = self.ident(i) else { continue };
            if w == "_"
                || matches!(w, "mut" | "ref" | "true" | "false" | "if" | "else" | "match" | "in" | "as" | "Some" | "None" | "Ok" | "Err")
                || w.starts_with(|c: char| c.is_ascii_uppercase())
            {
                continue;
            }
            if (i > from && self.is(i - 1, "::")) || (i + 1 < to && matches!(self.t[i + 1].s, "::" | "(" | "{" | ":")) {
                continue;
            }
            out.push((i, w));
        }
        out
    }

    /// Parse closure parameter names from `|a, mut b: usize, (c, d): (i64, i64)|`.
    /// Returns `(closing_bar_index, param_names)` if `open` opens a valid closure parameter list.
    fn closure_params(&self, open: usize, limit: usize) -> Option<(usize, Vec<&'a str>)> {
        let mut names = Vec::new();
        let (mut parens, mut brackets, mut angles, mut in_type) = (0usize, 0usize, 0usize, false);
        for j in open + 1..limit {
            let t = self.t[j].s;
            if t == "|" && parens == 0 && brackets == 0 && angles == 0 {
                return Some((j, names));
            }
            if matches!(t, ";" | "{" | "}") {
                return None;
            }
            if t == "(" {
                parens += 1;
                continue;
            }
            if t == ")" {
                if parens == 0 {
                    return None;
                }
                parens -= 1;
                continue;
            }
            if t == "[" {
                brackets += 1;
                continue;
            }
            if t == "]" {
                if brackets == 0 {
                    return None;
                }
                brackets -= 1;
                continue;
            }
            if in_type {
                if t == "<" {
                    angles += 1;
                } else if t == ">" {
                    angles = angles.saturating_sub(1);
                } else if t == "," && parens == 0 && brackets == 0 && angles == 0 {
                    in_type = false;
                }
                continue;
            }
            if t == ":" && parens == 0 && brackets == 0 {
                in_type = true;
                continue;
            }
            if let Some(id) = self.ident(j)
                && !matches!(id, "mut" | "ref" | "_")
                && !self.is(j + 1, "::")
                && !self.is(j + 1, "(")
            {
                names.push(id);
            }
        }
        None
    }

    /// A path from `start` back to itself along `edges`, as the names on the way.
    fn way_back<N: Ord + Copy>(start: N, edges: &BTreeMap<N, BTreeSet<N>>) -> Option<Vec<N>> {
        // Depth-first with its own stack: a body decides how long the chains are.
        let none = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut stack = vec![(start, edges.get(&start).unwrap_or(&none).iter())];
        while let Some((_, next)) = stack.last_mut() {
            match next.next() {
                None => {
                    stack.pop();
                }
                Some(n) if *n == start => return Some(stack.iter().map(|(name, _)| *name).collect()),
                Some(n) => {
                    if seen.insert(*n) {
                        stack.push((*n, edges.get(n).unwrap_or(&none).iter()));
                    }
                }
            }
        }
        None
    }

    /// The body's own types: none may contain itself, and none may take a name the generated
    /// code uses.
    fn types(&mut self, d: &mut Diags, generated: &[String]) {
        let mut items: Vec<(&str, usize, usize)> = Vec::new();
        for i in 0..self.t.len() {
            if !matches!(self.ident(i), Some("struct" | "enum" | "type")) {
                continue;
            }
            let Some(name) = self.name(i + 1) else { continue };
            if generated.iter().any(|g| g == name) {
                self.report(
                    d,
                    i + 1,
                    format!("body.rs defines `{name}`, which is the name of a type generated from spec.toml"),
                    "choose another name; run `kumi show <shard>/<script>` to see the generated types",
                );
            }
            match self.data_item_end(i) {
                Some(end) => items.push((name, i + 1, end)),
                None => self.report(d, i, format!("the type `{name}` is not written in a form a script body may use"), TOP_FIX),
            }
        }
        let names: BTreeSet<&str> = items.iter().map(|(n, _, _)| *n).collect();
        let mut edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (name, at, end) in &items {
            let out = edges.entry(name).or_default();
            for k in at + 1..*end {
                if let Some(word) = self.ident(k).filter(|w| names.contains(w)) {
                    out.insert(word);
                }
            }
        }
        for (name, at, _) in &items {
            if Self::way_back(*name, &edges).is_some() {
                self.report(
                    d,
                    *at,
                    format!("the type `{name}` contains itself: recursive types are not allowed in a script body"),
                    "a value nested without limit overflows the stack when it is dropped; keep the data flat, for example a Vec of rows with a parent index",
                );
                return;
            }
        }
    }

    /// `let _ = cx.db.x(...);` and `_ = cx.db.x(...);` throw a database failure away, and no
    /// lint speaks up for either.
    fn dropped_queries(&mut self, d: &mut Diags) {
        for i in 0..self.t.len() {
            if !(self.is(i, "_") && self.is(i + 1, "=") && !self.is(i + 2, "=")) {
                continue;
            }
            let from = if i > 0 && self.is(i - 1, "let") { i - 1 } else { i };
            let end = (i + 2..self.t.len()).find(|k| self.is(*k, ";")).unwrap_or(self.t.len());
            let query = (i + 2..end).any(|k| self.is(k, "cx") && self.is(k + 1, ".") && self.is(k + 2, "db") && self.is(k + 3, "."));
            let checked = (i + 2..end).any(|k| self.is(k, "?"));
            if query && !checked {
                let to = self.t.get(end).map_or(self.src.len(), |t| t.at);
                let text = self.src[self.t[from].at..to].split_whitespace().collect::<Vec<_>>().join(" ");
                self.report(d, i, format!("`{text}` ignores a failed query"), "end the call with `?` so a database failure stops the script: `cx.db.x(...)?;`");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(src: &str) -> Vec<&str> {
        lex(src).unwrap().into_iter().filter(|t| t.kind == Kind::Ident).map(|t| t.s).collect()
    }

    fn refused(src: &str) -> String {
        match lex(src) {
            Ok(t) => panic!("{src:?} should not lex, got {t:?}"),
            Err(e) => e.msg,
        }
    }

    #[test]
    fn code_after_every_kind_of_literal_is_still_code() {
        // In each line the word `seen` is code and `hidden` is text.
        for src in [
            r#"let a = "hidden"; seen"#,
            r#"let a = "hid\"den"; seen"#,
            r#"let a = "hidden\\"; seen"#,
            r#"let a = b"hidden\""; seen"#,
            r#"let a = c"hidden"; seen"#,
            r#"let a = br"hidden\"; seen; let b = '"';"#,
            r#"let a = cr"hidden\"; seen; let b = '"';"#,
            r#"let a = r"hidden\"; seen; let b = '"';"#,
            r##"let a = r#"hidden " hidden"#; seen"##,
            r###"let a = br##"hidden "# hidden"##; seen"###,
            r#"let a = '"'; seen; let b = '"';"#,
            r#"let a = '\''; seen; let b = '"';"#,
            r#"let a = '\\'; seen; let b = '\'';"#,
            r#"let a = b'"'; seen; let b = b'\'';"#,
            r#"let a = '\u{22}'; seen; let b = '\x22';"#,
            "/* hidden /* hidden */ \" hidden */ seen /* \" */",
            "/* hidden */ seen /* hidden /* hidden */ hidden */",
            "// hidden \" hidden\nseen // \"",
            "/// hidden \" hidden\nseen",
            "/*/ hidden */ seen",
            "/**/ seen /***/",
            "let a = 1r\"hidden\\\"; hidden\"; seen",
            "let a = 0b\"hidden\"; seen",
            "let a: &'static str = \"hidden\"; seen",
            "fn f<'a>(x: &'a str) { seen }",
            "let a = 'é'; seen; let b = \"hidden é\";",
            "let a = \"hidden\\\n hidden\"; seen",
        ] {
            let w = words(src);
            assert!(w.contains(&"seen"), "{src:?}: `seen` was taken for text: {w:?}");
            assert!(!w.contains(&"hidden"), "{src:?}: `hidden` was taken for code: {w:?}");
        }
    }

    #[test]
    fn numbers_ranges_and_glued_punctuation() {
        let t: Vec<&str> =
            lex("for i in 0..n { a[1..].len(); x.0.1; 1.5e3; 2.max(3); 0..=9; a::b; || -> i64 { 1 }; m => 1 }").unwrap().iter().map(|t| t.s).collect();
        assert_eq!(lex("1e-5 2.5E+10f64 0x1e-5 7e").unwrap().iter().map(|t| t.s).collect::<Vec<_>>(), ["1e-5", "2.5E+10f64", "0x1e", "-", "5", "7e"]);
        for want in ["0", "..", "n", "1", "x", "0.1", "1.5e3", "2", "max", "..=", "::", "->", "=>"] {
            assert!(t.contains(&want), "{want} missing in {t:?}");
        }
    }

    #[test]
    fn lines_are_counted_through_strings_and_comments() {
        let t = lex("a\n\"x\ny\"\n/* c\n/* d\n*/ */\nr#\"\n\"#\nlast").unwrap();
        assert_eq!(t.last().map(|t| (t.s, t.line)), Some(("last", 9)));
    }

    #[test]
    fn what_cannot_be_split_is_refused() {
        assert!(refused("let a = \"open").contains("string literal that never ends"));
        assert!(refused("let a = r#\"open\"").contains("raw string literal that never ends"));
        assert!(refused("/* /* */ open").contains("block comment that never ends"));
        assert!(refused("let r#loop = 1;").contains("does not start a raw string"));
        assert!(refused("let a = br#x;").contains("does not start a raw string"));
        assert!(refused("let a = foo\"x\";").contains("unknown prefix"));
        assert!(refused("let a = rb\"x\";").contains("unknown prefix"));
        assert!(refused("let a = c'x';").contains("followed by a quote"));
        assert!(refused("let a = x#y;").contains("followed by `#`"));
        assert!(refused("let a = 'ab';").contains("neither one character nor a lifetime"));
        assert!(refused("let a = ''';").contains("neither one character nor a lifetime"));
        assert!(refused("let a = '\\q';").contains("neither one character nor a lifetime"));
        assert!(refused("let a: &'r#x str;").contains("neither one character nor a lifetime"));
        assert!(refused("let a = #\"x\"#;").contains("directly followed by"));
        assert!(refused("let caf\u{e9} = 1;").contains("outside a string or comment"));
        assert!(refused("let a\u{a0}= 1;").contains("outside a string or comment"));
        assert!(refused("\u{feff}fn run() {}").contains("outside a string or comment"));
        assert!(refused("let a = 1;\rlet b = 2;").contains("not part of Rust code"));
        assert!(refused("let a = `x`;").contains("not part of Rust code"));
        assert!(refused("let a = 1 \\ 2;").contains("not part of Rust code"));
        assert!(refused("let a = $x;").contains("not part of Rust code"));
        assert!(refused("let a = \"x\"r\"\\\"; hidden(); let b = \"\";").contains("directly followed by a word"));
        assert!(refused("let a = 'x'b'\\'';").contains("directly followed by a word"));
        assert!(refused("let a = 1e-r\"\\\"; hidden(); let b = \"\";").contains("exponent has no digits"));
    }

    fn problems(src: &str) -> Vec<String> {
        let mut d = Diags::default();
        check(src, "body.rs", &["Input".to_string(), "Cx".to_string()], &mut d);
        d.list.into_iter().map(|x| x.msg).collect()
    }

    const RUN: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { Ok(Output {}) }\n";

    #[test]
    fn a_plain_body_has_no_problems() {
        let src = format!(
            "{RUN}const LIMIT: i64 = 3;\n#[derive(Debug, Clone, PartialEq)]\nstruct Line {{ n: i64 }}\nimpl Line {{ fn double(&self) -> i64 {{ self.n * 2 }} }}\n\
             fn total(xs: &[Line]) -> i64 {{ xs.iter().map(|l| l.double()).sum() }}\n\
             fn tail<'a>(xs: &'a [i64], from: usize) -> &'a [i64] {{ if !xs.is_empty() && from != 0 && from < xs.len() {{ &xs[from..] }} else {{ xs }} }}\n\
             fn pick(f: impl Fn(i64) -> i64) -> i64 {{ (0..LIMIT).map(|i| f(i)).max().unwrap_or(0) }}\n"
        );
        assert_eq!(problems(&src), Vec::<String>::new());
    }

    #[test]
    fn bindings_are_distinct_from_paths_and_conditions() {
        let local = "fn f() { let cfg = 1; let alloc = 2; let todo = 3; let Some(alloc) = Some(alloc) else { return }; let _ = cfg != alloc && todo != 0; }";
        assert!(problems(local).is_empty());
        let mut d = Diags::default();
        check_helper(local, "helpers/math.rs", &mut d);
        assert!(d.list.is_empty());
        check_helper("fn f() { while true {} }", "helpers/math.rs", &mut d);
        assert!(d.list.iter().any(|e| e.msg.contains("`while` is not allowed in a script body or helper")));
        for bad in [
            "#[cfg(test)] fn f() {}",
            "fn f() { let _ = cfg!(unix); }",
            "fn f() { let _ = alloc::vec::Vec::new(); }",
            "extern crate alloc;",
            "fn f() { todo!(); }",
        ] {
            assert!(!problems(bad).is_empty(), "{bad}");
        }
        // Local bindings named `run` inside `pub fn run` must not be misflagged as recursion.
        let run_locals = "\
            pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n\
                for run in [1, 2] { let _ = run + 1; }\n\
                for (_, run) in [(0, 1)] { let _ = run + 1; }\n\
                if let Some(run) = Some(1) { let _ = run + 1; }\n\
                if let Some(mut run) = Some(1) { run += 1; let _ = run; }\n\
                let Some(mut run) = Some(1) else { return Err(Error::NotFound) };\n\
                run += 1;\n\
                let _ = match Some(run) { Some(run) => run + 1, None => 0 };\n\
                let _ = match Some(1) { Some(run) => { run + 2 }, None => 0 };\n\
                Ok(Output { id: run })\n\
            }";
        assert!(problems(run_locals).is_empty(), "{:?}", problems(run_locals));
        // Actual recursion inside `if let` or via function value stays rejected.
        for rec in [
            "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { if let Some(x) = Some(1) { let _ = x; return run(cx, input); } Ok(Output { id: 1 }) }",
            "fn step(n: i64) -> i64 { [n].into_iter().map(step).sum() }",
        ] {
            assert!(problems(rec).iter().any(|m| m.contains("recursion")), "{rec}: {:?}", problems(rec));
        }
    }

    #[test]
    fn only_explicit_helper_items_can_be_imported_by_a_body() {
        for bad in [
            "use helpers::math::*;",
            "use helpers::math::{one, *};",
            "use helpers::math;",
            "pub use helpers::math::one;",
            "use super::math::one;",
            "fn f() { use helpers::math::one; }",
        ] {
            assert!(problems(bad).iter().any(|msg| msg.contains("`use` is not allowed")), "{bad}");
        }
        for import in ["use helpers::math::one;", "use helpers::math::{two as one};"] {
            assert!(problems(&format!("{import} fn f() {{ let _ = one as usize; }}")).iter().any(|msg| msg.contains("function cast")));
        }
    }

    #[test]
    fn what_differs_from_run_to_run_is_refused() {
        for (bad, says) in [
            ("let m: HashMap<i64, i64> = HashMap::from([(1, 2)]);", "`HashMap::from(..)` is not available"),
            ("let s = HashSet::<i64>::from([1, 2]);", "`HashSet::from(..)` is not available"),
            ("let x = 1; let p = &x as *const i64 as usize;", "a raw pointer is not allowed"),
            ("let mut x = 1; let p = &raw mut x;", "a raw pointer is not allowed"),
            ("let v = vec![1]; let p = format!(\"{:?}\", v.as_ptr());", "`as_ptr` is not allowed"),
            ("let x = 1; let s = format!(\"at {:p}\", &x);", "`{:p}` in `format!` is not allowed"),
            ("let x = 1; let s = format!(\"{x:>20p}\");", "`{:p}` in `format!` is not allowed"),
            ("let at = helper as usize;", "a function cast to a number"),
            ("let at = Vec::<i64>::new as usize;", "a function cast to a number"),
            ("let at = i64::abs as u64;", "a function cast to a number"),
            ("let at = drop::<i64> as usize;", "a function cast to a number"),
            ("let at = Some::<i64> as usize;", "a function cast to a number"),
            ("let at = Pair as usize;", "a function cast to a number"),
        ] {
            let body = format!("{RUN}struct Pair(i64, i64);\nfn helper() {{}}\nfn f() {{ {bad} }}");
            assert!(problems(&body).iter().any(|m| m.contains(says)), "{bad}: {:?}", problems(&body));
        }
        for good in [
            "let mut m: HashMap<i64, i64> = HashMap::new(); m.insert(1, 2); let n: HashSet<i64> = m.keys().copied().collect();",
            "let m = HashMap::<i64, i64>::with_capacity(4); let s: HashSet<i64> = HashSet::from_iter([1, 2]);",
            "let a = 2; let b = 3; let c = a * b; let r = &a; let d = *r * 2; let s = format!(\"{{:p}} {a:?} {b:>4} p\");",
            "let raw = 3; let x = &raw; let mut y = *x;",
            "let n = 3; let a = n as usize; let b = i64::MAX as u64; let c = (n as i64) < 4 && n as u8 > 2; let d = v.len() as i64 + s.helper as i64;",
            "let k = Kind::Small as i64; let z = <Pair as Default>::default(); let w = helper() as i64; let o = Some(n as i64);",
        ] {
            let body = format!("{RUN}#[derive(Default)]\nstruct Pair(i64, i64);\nenum Kind {{ Small }}\nfn helper() -> i32 {{ 1 }}\nfn f() {{ {good} }}");
            assert_eq!(problems(&body), Vec::<String>::new(), "{good}");
        }
    }

    #[test]
    fn recursion_is_found_through_any_chain() {
        assert!(problems(&format!("{RUN}fn a(n: i64) -> i64 {{ a(n - 1) }}"))[0].contains("`a` can call itself"));
        assert!(
            problems(&format!("{RUN}fn a(n: i64) -> i64 {{ b(n) }}\nfn b(n: i64) -> i64 {{ c(n) }}\nfn c(n: i64) -> i64 {{ a(n) }}"))[0]
                .contains("through `b` and `c`")
        );
        assert!(
            problems(&format!("{RUN}fn a(n: i64) -> i64 {{ [1].iter().map(|_| b(n)).sum() }}\nfn b(n: i64) -> i64 {{ let f = a; f(n) }}"))[0]
                .contains("can call itself")
        );
        assert!(problems(&format!("{RUN}struct S;\nimpl S {{ fn go(&self) {{ self.go() }} }}"))[0].contains("`go` can call itself"));
        assert!(problems(&format!("{RUN}struct S;\nimpl S {{ fn new() -> S {{ Self::new() }} }}"))[0].contains("`new` can call itself"));
        assert!(problems("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { let run = input; let _ = run; Ok(Output {}) }").is_empty());
        assert!(
            problems(&format!(
                "{RUN}struct A {{ other:B }} struct B; impl A {{ fn to_json(&self) {{ self.other.to_json() }} }} impl B {{ fn to_json(&self) {{ }} }}"
            ))
            .is_empty()
        );
        assert!(problems(&format!("{RUN}struct A {{ other:B }} struct B; impl A {{ fn to_json(&self) {{ self.other.to_json() }} }} impl B {{ fn to_json(&self) {{ self.to_json() }} }}"))[0].contains("can call itself"));
        assert!(problems("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { let Some(run) = input.run else { return Ok(Output {}) }; let _ = run; Ok(Output {}) }").is_empty());
        let alias_cycle = "type Other = B; struct A { other: Other } struct B;
            impl A { fn go(&self) { self.other.more(self) } }
            impl B { fn more(&self, x: &A) { x.go() } }";
        assert!(problems(&format!("{RUN}{alias_cycle}"))[0].contains("can call itself"));
        // A semicolon inside a block or array-repeat expression on a `let` RHS must not
        // prematurely shadow the function name before the `let` statement finishes.
        assert!(
            problems(&format!("{RUN}fn boom(n: i64) -> i64 {{ let boom = {{ 0; boom(n - 1) }}; boom }}"))[0].contains("`boom` can call itself"),
            "block-RHS recursion bypass must be caught"
        );
        assert!(
            problems(&format!("{RUN}fn boom(n: i64) -> i64 {{ let boom = [0; 1][boom(n - 1) as usize]; boom }}"))[0].contains("`boom` can call itself"),
            "array-repeat-RHS recursion bypass must be caught"
        );
        // Valid shadowing after the `let` statement ends is still allowed.
        assert_eq!(problems(&format!("{RUN}fn helper(n: i64) -> i64 {{ let helper = {{ let x = 1; x + n }}; helper }}")), Vec::<String>::new());
        // Closure parameters shadow outer functions of the same name inside the closure only.
        assert_eq!(
            problems(&format!(
                "{RUN}fn recipients(xs: &[usize]) -> i64 {{ xs.iter().map(|&recipients| recipients as i64).sum() }}\n\
                 fn typed(xs: &[usize]) -> i64 {{ xs.iter().fold(0i64, |acc, &typed: &usize| acc + typed as i64) }}\n\
                 fn blocked(xs: &[usize]) -> i64 {{ xs.iter().map(|blocked| {{ blocked as i64 }}).sum() }}"
            )),
            Vec::<String>::new(),
            "closure parameter shadowing outer fn must not trigger E010"
        );
        // Real recursion inside or right after a closure must still be caught.
        assert!(
            problems(&format!("{RUN}fn boom(xs: &[usize]) -> i64 {{ let _ = xs.iter().map(|boom| boom as i64).sum::<i64>(); boom(xs) }}"))[0]
                .contains("`boom` can call itself"),
            "recursion after closure shadowing must still be caught"
        );
        assert!(
            problems(&format!("{RUN}fn boom(xs: &[usize]) -> i64 {{ xs.iter().map(|x| {{ x as i64 }} + boom(xs)).sum() }}"))[0]
                .contains("`boom` can call itself"),
            "recursion inside closure must still be caught"
        );
        // A std method or constructor of the same name is not the body's function.
        assert_eq!(
            problems(&format!(
                "{RUN}struct S {{ v: Vec<i64> }}\nimpl S {{ fn new() -> S {{ S {{ v: Vec::new() }} }} }}\nfn len(xs: &[i64]) -> usize {{ xs.len() }}"
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn recursion_is_found_across_helper_files() {
        let way = |files: &[(&str, &str)]| {
            let files: Vec<(String, String)> = files.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            recursion_across(&files).map(|w| w.join(" "))
        };
        let b = "pub fn g(n: i64) -> i64 { if n == 0 { 0 } else { super::a::f(n - 1) } }";
        for a in [
            "pub fn f(n: i64) -> i64 { super::b::g(n) }",
            "pub fn f(n: i64) -> i64 { helpers::b::g(n) }",
            "use super::b;\npub fn f(n: i64) -> i64 { b::g(n) }",
            "use super::b as other;\npub fn f(n: i64) -> i64 { other::g(n) }",
            "use super::b::g;\npub fn f(n: i64) -> i64 { g(n) }",
            "use super::b::{g as h};\npub fn f(n: i64) -> i64 { h(n) }",
            "use helpers::{c, b::{h, g}};\npub fn f(n: i64) -> i64 { g(n) }",
            "use super::b::*;\npub fn f(n: i64) -> i64 { g(n) }",
            "pub fn f(n: i64) -> i64 { [n].iter().copied().map(super::b::g).sum() }",
        ] {
            assert_eq!(way(&[("a", a), ("b", b), ("c", "pub fn k() {}")]).as_deref(), Some("a::f b::g a::f"), "{a}");
        }
        // Through a function between, in the same file and in a third.
        let between = "pub fn f(n: i64) -> i64 { inner(n) }\nfn inner(n: i64) -> i64 { super::c::k(n) }";
        assert_eq!(way(&[("a", between), ("b", b), ("c", "pub fn k(n: i64) -> i64 { super::b::g(n) }")]).as_deref(), Some("a::f a::inner c::k b::g a::f"));
        // Files that know each other, and no function that comes back to itself.
        for (a, b) in [
            ("pub fn f(n: i64) -> i64 { super::b::g(n) }", "pub fn g(n: i64) -> i64 { super::a::other(n) }"),
            ("pub struct S { pub g: i64 }\npub fn f(s: &S) -> i64 { let g = s.g; g + super::b::g(s) }", "pub fn g(s: &super::a::S) -> i64 { s.g }"),
            ("pub fn f(n: i64) -> i64 { n }\npub fn other() -> i64 { super::b::g(1) }", "pub fn g(n: i64) -> i64 { super::a::f(n) }"),
            ("pub fn f(v: &V) -> i64 { v.g() + super::b::h() }", "pub fn g(n: i64) -> i64 { super::a::f(n) }\npub fn h() -> i64 { 1 }"),
            ("pub fn f() -> String { \"super::b::g()\".to_string() /* super::b::g() */ }", "pub fn g() -> String { super::a::f() }"),
        ] {
            assert_eq!(way(&[("a", a), ("b", b)]), None, "{a}\n{b}");
        }
    }

    #[test]
    fn open_ranges_are_told_from_slices_and_patterns() {
        for bad in [
            "for _ in 0u64.. {}",
            "let r = (0..).take(5);",
            "let r = [0..];",
            "let r = vec![1..];",
            "for r in [0..] {}",
            "let a = x..;",
            "if true {} [0..].len();",
            "g(1..)",
            "let a = get(1..);",
            "let a = v.iter().zip(0..);",
            "v.get(g(1..));",
            "g(1..).contains(&2);",
            "g::<i64>(1..).contains(&2);",
            "let a = [(1..)].contains(&x);",
            "(1..).filter(|n| *n > 3).contains(&2);",
            "(x, 1..).contains(&2);",
        ] {
            assert!(problems(&format!("{RUN}fn f() {{ {bad} }}")).iter().any(|m| m.contains("open-ended range")), "{bad}");
        }
        for good in [
            "let a = &v[1..];",
            "let a = (1..).contains(&n) && !(n + 1..).contains(&1);",
            "let a = &v[i + 1..];",
            "let a = &s[..3];",
            "let a = &v[..];",
            "let Output { .. } = o;",
            "let [first, ..] = xs;",
            "for i in 0..n {}",
            "for i in 0..=n {}",
            "let a = &g()[2..];",
            "let (a, ..) = t;",
            "let a = S { x: 1, ..base };",
            "let a = s.get(2..);",
            "v.drain(1..);",
            "let r = m.range(5..).count();",
            "v.splice(1.., [7]);",
        ] {
            assert_eq!(problems(&format!("{RUN}fn f() {{ {good} }}")), Vec::<String>::new(), "{good}");
        }
    }
}
