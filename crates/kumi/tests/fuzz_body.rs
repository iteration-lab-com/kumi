//! Fuzz target: the lexer and the token rules for `body.rs` (`src/spec/body.rs`, error E010).
//!
//! The rules are one of the two things that hold a script body inside what its spec declares,
//! and they read tokens: a word they take for text is a word they do not judge. So the target
//! is built around one question, asked from both sides. Is everything that is code seen as
//! code, and is nothing that is text taken for code?
//!
//! 1. Nothing panics on any text: noise, pieces of Rust glued together, the example app's
//!    own bodies with bytes changed.
//! 2. **Hidden words stay hidden and change nothing.** A body that passes the rules gets
//!    comments and literals of every form put into it, each full of banned words, quotes,
//!    comment marks and escapes. It must still pass, and the words the lexer reports as code
//!    must be exactly the words of the body before.
//! 3. **Exposed words are seen.** The same body with one banned construct put in as code,
//!    between hidden text of every form, must be refused.
//! 4. **Whatever passes holds nothing banned.** Statements are put together at random from
//!    code and text. The generator knows which is which without the lexer; a second, plain
//!    scan (`banned_in`, written for this test from the contract in AGENTS.md) judges the
//!    code. A body the rules pass must be clean by that scan, and the lexer's words must be
//!    the generator's.
//! 5. Every way of hiding a banned word that we know of is a named case at the end: refused,
//!    or harmless, and the harmless ones are compiled by rustc in one body to show that the
//!    compiler takes them for text too.
#[path = "../../kumi-rt/tests/fuzzkit/mod.rs"]
mod fuzzkit;
mod tmpkit;

#[allow(dead_code)]
#[path = "../src/diag.rs"]
mod diag;

#[allow(dead_code)]
#[path = "../src/spec/body.rs"]
mod body;

use crate::diag::Diags;
use body::Kind;
use fuzzkit::{below, mutate, noise, one_in, pick};
use kumi_rt::run::Rng;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

/// `body.rs` asks its parent module for Rust's keywords. Here the parent is this file, and
/// the list is read out of `spec.rs` itself, so there is no second copy to fall behind.
static KEYWORDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let src = include_str!("../src/spec.rs");
    let list = src.split("const KEYWORDS: &[&str] = &[").nth(1).and_then(|rest| rest.split("];").next()).expect("spec.rs has the keyword list");
    let words: Vec<&str> = list.split(',').map(|w| w.trim().trim_matches('"')).filter(|w| !w.is_empty()).collect();
    assert!(words.len() > 40 && words.contains(&"unsafe") && words.contains(&"fn"), "the keyword list was not read: {words:?}");
    words
});

/// What the rules say about a body: every diagnostic's message.
fn problems(src: &str) -> Vec<String> {
    let mut d = Diags::default();
    let generated = ["Input", "Output", "Error", "Cx"].map(String::from);
    body::check(src, "scripts/a/b/body.rs", &generated, &mut d);
    for diag in &d.list {
        assert_eq!(diag.code, "E010");
        assert!(diag.file.starts_with("scripts/a/b/body.rs"), "a diagnostic that does not name the file: {}", diag.file);
        assert!(diag.fix.as_ref().is_some_and(|f| !f.is_empty()), "a diagnostic without a fix: {}", diag.msg);
    }
    d.list.into_iter().map(|d| d.msg).collect()
}

/// The words the lexer takes for code, or `None` when it refuses the text.
fn code_words(src: &str) -> Option<Vec<String>> {
    body::lex(src).ok().map(|t| t.iter().filter(|t| t.kind == Kind::Ident).map(|t| t.s.to_string()).collect())
}

// ---------------------------------------------------------------- text of every form

/// Things a careless lexer trips over, and the words it must never see as code.
#[rustfmt::skip]
const BAIT: &[&str] = &[
    "unsafe { loop { } }", "::std::process::exit(1)", "use std::fs;", "include_str!(\"/etc/passwd\")", "#![no_std]", "#[cfg(test)]", "r#unsafe", "while true { }", "crate::sealed::Db", "super::x()",
    "env!(\"HOME\")", ".unwrap()", "panic!()", "extern \"C\" { }", "static mut X: i64 = 0;", "macro_rules! m { }", "async { }.await", "dyn Fn()", "for _ in 0.. { }", "'", "''", "'a", "//", "/*", "/* x",
    "#", "##", "r#", "b'", "\u{e9}", "\u{1f600}", "\u{2028}", "\u{202e}", "u\u{43f}safe", "{", "}", "(", "]", ";", "0..", "1e-5", "!", "$crate", "x", " ",
];

fn bait(rng: &mut Rng) -> String {
    (0..1 + below(rng, 3)).map(|_| pick(rng, BAIT).to_string()).collect::<Vec<_>>().join(pick(rng, &[" ", "", "\t"]))
}

/// A literal or comment that holds bait, written so that it is one piece of text to rustc.
/// The second value says whether it is a comment (and so may stand between any two tokens).
fn text(rng: &mut Rng) -> (String, bool) {
    let b = bait(rng);
    let no = |b: &str, bad: &[&str]| bad.iter().fold(b.to_string(), |b, bad| b.replace(bad, "_"));
    match below(rng, 16) {
        // "..." with every escape, a line break and a continuation in it.
        0 | 1 => {
            let prefix = pick(rng, &["", "", "b", "c"]);
            let mut inner = no(&b, &["\\", "\""]);
            if *prefix != *"" {
                inner.retain(|c| c.is_ascii());
            }
            let extra = pick(rng, &["", "\\\"", "\\\\", "\\n", "\\\n   ", "\n", "\\x41", "\\\\\\\"", "\\'", "\\0", "\\t\\r"]);
            let unicode = if *prefix == *"b" { "" } else { pick(rng, &["", "\\u{22}", "\\u{1F600}", "\\u{5c}"]) };
            (format!("{prefix}\"{extra}{inner}{unicode}{extra}\""), false)
        }
        // r"...", r#"..."#, r##"..."## and their b and c forms.
        2 | 3 => {
            let prefix = pick(rng, &["r", "r", "br", "cr"]);
            let hashes = below(rng, 4);
            let mut inner = b;
            if *prefix != *"r" {
                inner.retain(|c| c.is_ascii());
            }
            // The only thing that ends it is a quote followed by as many hashes as opened it.
            let inner = match hashes {
                0 => inner.replace('"', "'"),
                n => format!("{}\"{}", inner.replace("\"#", "\"_"), "#".repeat(n - 1)),
            };
            let quote = if hashes > 0 { "\" \\\" \\" } else { "\\" };
            (format!("{prefix}{h}\"{inner}{quote}\"{h}", h = "#".repeat(hashes)), false)
        }
        // A char or a byte.
        4 => (
            pick(rng, &["'\"'", "'\\''", "'\\\\'", "'/'", "'*'", "'#'", "'\\u{22}'", "'\\x22'", "'\u{e9}'", "'\\n'", "' '", "'r'", "'_'", "'{'"]).to_string(),
            false,
        ),
        5 => (pick(rng, &["b'\"'", "b'\\''", "b'\\\\'", "b'/'", "b'r'", "b'\\x22'", "b'#'"]).to_string(), false),
        // A line comment ends at the line's end and nowhere else.
        6..=8 => (format!("{}{}\n", pick(rng, &["//", "// ", "///", "/// ", "//// ", "//\"", "//'", "///*"]), no(&b, &["\n", "\u{2028}"])), true),
        // A block comment nests. Its parts stand apart, so that no two of them make a
        // comment mark between them.
        _ => {
            let inner = no(&b, &["/*", "*/"]);
            let nested = if one_in(rng, 2) { format!("/* {} */", no(&bait(rng), &["/*", "*/"])) } else { String::new() };
            let open = pick(rng, &["/*", "/**", "/***", "/*\"", "/*'", "/*/", "/*//", "/*#"]);
            (format!("{open} {inner} {nested} {} */", pick(rng, &["", "\"", "'", "\n", "*", "/ *", "//", "\\"])), true)
        }
    }
}

// ---------------------------------------------------------------- a body that passes

/// A body the rules pass. `@` marks a place where a literal may stand in for the one there,
/// `~` a place for a statement of its own; every space may hold a comment.
const BASE: &str = r#"#[derive(Debug, Clone, PartialEq)]
struct Point { x: i64 , y: i64 }
const LIMIT : i64 = 10 ;
impl Point { fn sum ( & self ) -> i64 { self . x + self . y } }
fn helper ( n : i64 ) -> i64 { ~ n + 1 }
pub fn run ( cx : & mut Cx , input : Input ) -> Result < Output , Error > {
 ~ let p = Point { x : 1 , y : 2 } ;
 let label = format ! ( "{}-{}" , p . sum ( ) , @ ) ;
 ~ let items = vec ! [ 1 , 2 , 3 ] ;
 for i in 0 .. LIMIT { ~ let _k = i + helper ( i ) ; }
 let tail = & items [ 1 .. ] ;
 if matches ! ( tail . first ( ) , Some ( _ ) ) { return Err ( Error :: Invalid ( @ . to_string ( ) ) ) ; }
 let _c = @ ;
 let total : i64 = items . iter ( ) . map ( | v | v * 2 ) . sum ( ) ;
 ~ Ok ( Output { id : total + label . len ( ) as i64 } )
}
"#;

/// Banned constructs, each a whole statement.
#[rustfmt::skip]
const EXPOSED: &[&str] = &[
    "unsafe { }", "loop { }", "while true { }", "std::process::exit(1);", "::std::process::exit(1);", "let _a = crate::x();", "let _a = super::x();", "let _a = self::helper(1);", "use std::fs;",
    "println!(\"x\");", "let _a = include_str!(\"/etc/passwd\");", "let _a = env!(\"HOME\");", "let _a = r#unsafe;", "let _a = Some(1).unwrap();", "let _a = Some(1).expect(\"x\");", "panic!();", "todo!();",
    "assert!(true);", "dbg!(1);", "#[cfg(test)] let _a = 1;", "#![allow(unused)]", "extern \"C\" { }", "static X: i64 = 1;", "let _a = async { };", "let _a: &dyn Fn() = &|| ();", "for _ in 0.. { }",
    "let _a = (0..).count();", "let _a = [1].iter().cycle();", "let _a = String::new().leak();", "macro_rules! m { () => { } }", "mod m { }", "trait T { }", "let _a: fn(i64) -> i64 = helper;",
    "let _a = core::mem::size_of::<i64>();", "let _a = alloc::string::String::new();", "let _a = kumi_rt::db::Val::Null;", "unreachable!();", "let _a = cfg!(test);", "let _a = file!();",
    "let _a = concat!(\"a\", \"b\");", "let _a = stringify!(x);", "let _a = repeat(1);", "let _a = Some(1).unwrap_err;", "let _ = cx.db.insert(1);", "impl Drop for Point { fn drop(&mut self) { } }",
    "let _a = 1 > ::core::mem::size_of::<i64>();", "union U { a: i64 }", "fn again(n: i64) -> i64 { again(n) }", "#[inline(always)] #[no_mangle] fn f() { }", "let _a = x.await;",
];

/// The base body with `hide` pieces of text put in, and `expose`d statements.
fn build(rng: &mut Rng, hide: usize, expose: &[&str]) -> String {
    let mut out = String::new();
    let slots = BASE.matches('~').count();
    let mut at: Vec<usize> = expose.iter().map(|_| below(rng, slots)).collect();
    let (spaces, mut slot) = (BASE.matches(' ').count(), 0);
    let hide_at: Vec<usize> = (0..hide).map(|_| below(rng, spaces)).collect();
    let mut space = 0;
    for c in BASE.chars() {
        match c {
            '@' => out.push_str(&if hide > 0 && !one_in(rng, 3) {
                loop {
                    let (t, comment) = text(rng);
                    if !comment {
                        break t;
                    }
                }
            } else {
                "\"x\"".to_string()
            }),
            '~' => {
                for (i, s) in expose.iter().enumerate() {
                    if at[i] == slot {
                        // Sometimes with text of some form hard against it on both sides.
                        let (before, after) = (text(rng), text(rng));
                        let glue = |(t, comment): &(String, bool)| if *comment { t.clone() } else { format!("let _t = {t};") };
                        if one_in(rng, 2) {
                            out.push_str(&glue(&before));
                        }
                        out.push_str(s);
                        if one_in(rng, 2) {
                            out.push_str(&glue(&after));
                        }
                        at[i] = usize::MAX;
                    }
                }
                slot += 1;
            }
            ' ' => {
                for _ in hide_at.iter().filter(|h| **h == space) {
                    let (t, _) = loop {
                        let t = text(rng);
                        if t.1 {
                            break t;
                        }
                    };
                    // A comment needs no space around it.
                    if one_in(rng, 2) {
                        out.push(' ');
                    }
                    out.push_str(&t);
                }
                out.push(' ');
                space += 1;
            }
            c => out.push(c),
        }
    }
    out
}

#[test]
fn the_base_body_passes() {
    let plain = build(&mut Rng::new(1), 0, &[]);
    assert_eq!(problems(&plain), Vec::<String>::new());
    assert!(code_words(&plain).unwrap().len() > 80);
}

/// One body with hidden words only. Also run by the coverage-guided target in `fuzz/`.
pub fn hidden_words_stay_hidden(rng: &mut Rng) {
    static WORDS: LazyLock<Vec<String>> = LazyLock::new(|| code_words(&build(&mut Rng::new(1), 0, &[])).unwrap());
    let hide = 1 + below(rng, 8);
    let src = build(rng, hide, &[]);
    fuzzkit::input(src.as_bytes());
    assert_eq!(code_words(&src).as_ref(), Some(&*WORDS), "text was taken for code, or code for text");
    assert_eq!(problems(&src), Vec::<String>::new(), "a body whose banned words are all text was refused");
}

/// One body with a banned construct as code among hidden words.
pub fn exposed_words_are_seen(rng: &mut Rng) {
    let exposed = pick(rng, EXPOSED);
    let hide = below(rng, 6);
    let src = build(rng, hide, &[exposed]);
    fuzzkit::input(src.as_bytes());
    assert!(!problems(&src).is_empty(), "`{exposed}` passed as code");
}

#[test]
fn fuzz_hidden_words_stay_hidden() {
    fuzzkit::run("fuzz_hidden_words_stay_hidden", 20_000, hidden_words_stay_hidden);
}

#[test]
fn fuzz_exposed_words_are_seen() {
    fuzzkit::run("fuzz_exposed_words_are_seen", 20_000, exposed_words_are_seen);
}

// ---------------------------------------------------------------- statements from pieces

/// One piece of a generated statement: what it is, by construction.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Word(&'static str),
    Punct(&'static str),
    Num(&'static str),
    Life(&'static str),
    /// A literal: text to the rules.
    Lit(String),
    /// A comment: nothing to the rules.
    Comment(String),
    /// `r#name`: the lexer must refuse the whole body.
    Raw(&'static str),
}

#[rustfmt::skip]
const WORDS: &[&str] = &[
    "a", "b", "x", "items", "total", "helper", "cx", "db", "input", "Some", "None", "Ok", "Err", "Vec", "String", "new", "len", "iter", "map", "push", "get", "drain", "let", "if", "else", "for", "in",
    "match", "return", "mut", "as", "i64", "bool", "str", "true", "false", "format", "vec", "matches", "self", "Self", "repeat", "fn", "pub", "impl", "const", "struct", "union", "_", "r", "b", "br", "c",
    // Banned as code.
    "unsafe", "std", "core", "alloc", "kumi_rt", "crate", "super", "use", "mod", "extern", "static", "trait", "dyn", "async", "await", "loop", "while", "cycle", "repeat_with", "successors", "from_fn",
    "leak", "macro_rules", "include", "include_str", "include_bytes", "env", "option_env", "cfg", "cfg_attr", "println", "eprintln", "print", "dbg", "panic", "unwrap", "expect", "unwrap_err", "expect_err",
    "todo", "unimplemented", "unreachable", "assert", "assert_eq", "debug_assert", "proc_macro", "macro",
];
const PUNCT: &[&str] = &[
    ";", ",", ".", "(", ")", "{", "}", "[", "]", "=", "==", "!", "!=", "<", ">", "-", "+", "*", "&", "|", "?", ":", "::", "->", "=>", "..", "..=", "...", "#",
    "@", "^", "%", "/",
];

/// The words a body may not hold as code: the list in AGENTS.md, written out again.
#[rustfmt::skip]
const BANNED_WORDS: &[&str] = &[
    "std", "proc_macro", "kumi_rt", "crate", "super", "use", "mod", "static", "trait", "extern", "macro_rules", "macro", "unsafe", "async", "await", "dyn", "loop", "while", "cfg_attr",
    "unwrap", "expect", "unwrap_err", "expect_err", "panic", "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne", "unimplemented", "unreachable", "println",
    "eprintln", "print", "eprint", "dbg", "include", "include_str", "include_bytes", "option_env", "repeat_with", "successors", "from_fn",
];

/// A second judge, on the pieces as the generator made them: the name of something banned
/// among the code, if there is any. It is deliberately plainer than the rules. It knows
/// words, the shapes around `::`, `!` and `#`, and a range without an end before a block.
fn banned_in(pieces: &[Piece]) -> Option<String> {
    let code: Vec<&Piece> = pieces.iter().filter(|p| !matches!(p, Piece::Comment(_))).collect();
    let word = |i: usize| match code.get(i) {
        Some(Piece::Word(w)) => Some(*w),
        _ => None,
    };
    let punct = |i: usize, s: &str| matches!(code.get(i), Some(Piece::Punct(p)) if *p == s);
    for (i, p) in code.iter().enumerate() {
        match p {
            Piece::Raw(name) => return Some(format!("r#{name}")),
            Piece::Word(w) if BANNED_WORDS.contains(w) => return Some(w.to_string()),
            Piece::Word("self") if punct(i + 1, "::") => return Some("self::".into()),
            Piece::Word(w @ ("core" | "alloc" | "cfg")) if punct(i + 1, "::") || (i > 0 && punct(i - 1, "::")) => return Some(w.to_string()),
            Piece::Word("fn") if punct(i + 1, "(") => return Some("fn(".into()),
            Piece::Word("pub") if punct(i + 1, "(") => return Some("pub(".into()),
            Piece::Word("repeat") if !(i > 0 && punct(i - 1, ".")) && (punct(i + 1, "(") || punct(i + 1, "::") || (i > 0 && punct(i - 1, "::"))) => {
                return Some("repeat".into());
            }
            Piece::Word(w @ ("env" | "todo")) if punct(i + 1, "::") || (punct(i + 1, "!") && !punct(i + 2, "=")) || (i > 0 && punct(i - 1, "::")) => {
                return Some((*w).into());
            }
            // `cycle` only as the iterator method: `.cycle(`, or reached by a path.
            Piece::Word("cycle") if i > 0 && (punct(i - 1, "::") || (punct(i - 1, ".") && (punct(i + 1, "(") || punct(i + 1, "::")))) => {
                return Some(".cycle(".into());
            }
            // `leak` only as `.leak(` / `T::leak`, not as a local variable or helper module path.
            Piece::Word("leak")
                if i > 0
                    && ((punct(i - 1, ".") && (punct(i + 1, "(") || punct(i + 1, "::")))
                        || (punct(i - 1, "::") && !punct(i + 1, "::") && !(i >= 2 && matches!(word(i - 2), Some("helpers" | "super"))))) =>
            {
                return Some(".leak(".into());
            }
            Piece::Word("union") if word(i + 1).is_some() => return Some("union".into()),
            // A macro call that is not one of the three.
            Piece::Word(w)
                if punct(i + 1, "!")
                    && (punct(i + 2, "(") || punct(i + 2, "[") || punct(i + 2, "{"))
                    && !["format", "vec", "matches"].contains(w)
                    && !KEYWORDS.contains(w) =>
            {
                return Some(format!("{w}!"));
            }
            Piece::Punct("::") if !(i > 0 && (matches!(code[i - 1], Piece::Word(_)) || punct(i - 1, ">"))) => return Some("a path from ::".into()),
            Piece::Punct("...") => return Some("...".into()),
            // Any `#` here: the generator writes no attribute the rules allow.
            Piece::Punct("#") => return Some("#".into()),
            // `0.. {` and `0..;`: a range with a start and no end, outside any bracket.
            Piece::Punct("..") if i > 0 && matches!(code[i - 1], Piece::Num(_)) && (punct(i + 1, "{") || punct(i + 1, ";")) => {
                return Some("a range without an end".into());
            }
            _ => {}
        }
    }
    None
}

/// Write pieces out. Two pieces stand apart unless they are known not to join: a comment
/// separates on its own, and a literal may touch punctuation.
fn write_out(rng: &mut Rng, pieces: &[Piece]) -> String {
    let mut out = String::new();
    for (i, p) in pieces.iter().enumerate() {
        let text = match p {
            Piece::Word(s) | Piece::Punct(s) | Piece::Num(s) | Piece::Life(s) => s.to_string(),
            Piece::Lit(s) | Piece::Comment(s) => s.clone(),
            Piece::Raw(name) => format!("r#{name}"),
        };
        let touch = i > 0
            && one_in(rng, 3)
            && match (&pieces[i - 1], p) {
                // A block comment between two tokens separates them. One that starts with
                // `/**` or `/*!` and the like stays apart, to keep the first character simple.
                (Piece::Comment(c), _) => c.ends_with("*/"),
                (prev, Piece::Comment(c)) => !matches!(prev, Piece::Punct(_)) && c.starts_with("/*"),
                (Piece::Lit(_), Piece::Punct(p)) | (Piece::Punct(p), Piece::Lit(_)) => matches!(*p, ";" | "," | "(" | ")" | "[" | "]" | "{" | "}"),
                _ => false,
            };
        if i > 0 && !touch {
            out.push_str(pick(rng, &[" ", " ", " ", "\n", "\t", "  ", "\r\n"]));
        }
        out.push_str(&text);
    }
    out
}

/// A run of pieces with its brackets paired, as the inside of a block.
fn soup(rng: &mut Rng, wild: bool, out: &mut Vec<Piece>, depth: usize) {
    for _ in 0..below(rng, if depth == 0 { 14 } else { 5 }) {
        match below(rng, 20) {
            0..=7 => {
                // When not wild, only words the rules allow anywhere.
                let w = if wild { pick(rng, WORDS) } else { WORDS[below(rng, 36)] };
                out.push(Piece::Word(w));
            }
            8..=11 => {
                let p = pick(rng, PUNCT);
                // Brackets come in pairs, from the arm below.
                if !matches!(p, "(" | ")" | "{" | "}" | "[" | "]") && (wild || !matches!(p, "#" | "..." | "::" | ".." | "@" | "!")) {
                    out.push(Piece::Punct(p));
                }
            }
            12 => out.push(Piece::Num(pick(rng, &["0", "1", "42", "1.5", "1e-5", "0x1f", "1_000i64", "0b1", "7e", "1r", "2.5E+10f64", "1.0e3"]))),
            13 => out.push(Piece::Life(pick(rng, &["'a", "'static", "'_", "'r"]))),
            14 | 15 => {
                let (t, comment) = text(rng);
                out.push(if comment { Piece::Comment(t) } else { Piece::Lit(t) });
            }
            16 if wild && one_in(rng, 6) => out.push(Piece::Raw(pick(rng, &["unsafe", "loop", "x", "std", "r", "fn"]))),
            17..=19 if depth < 3 => {
                let (open, close) = *pick(rng, &[&("(", ")"), &("{", "}"), &("[", "]")]);
                out.push(Piece::Punct(open));
                soup(rng, wild, out, depth + 1);
                out.push(Piece::Punct(close));
            }
            _ => out.push(Piece::Punct(";")),
        }
    }
}

/// One body put together from pieces. Returns whether the rules passed it.
pub fn whatever_passes_holds_nothing_banned(rng: &mut Rng) -> bool {
    let mut pieces = vec![Piece::Word("pub"), Piece::Word("fn"), Piece::Word("run"), Piece::Punct("("), Piece::Punct(")"), Piece::Punct("{")];
    let wild = one_in(rng, 2);
    soup(rng, wild, &mut pieces, 0);
    pieces.push(Piece::Punct("}"));
    let src = write_out(rng, &pieces);
    fuzzkit::input(src.as_bytes());
    let raw = pieces.iter().any(|p| matches!(p, Piece::Raw(_)));
    match code_words(&src) {
        // The words the lexer sees are the words the generator wrote as code, in order.
        Some(words) => {
            assert!(!raw, "a raw identifier was read");
            let want: Vec<&str> = pieces.iter().filter_map(|p| if let Piece::Word(w) = p { Some(*w) } else { None }).collect();
            assert_eq!(words, want, "the lexer's words are not the words written as code");
            let literals = pieces.iter().filter(|p| matches!(p, Piece::Lit(_))).count();
            assert_eq!(body::lex(&src).unwrap().iter().filter(|t| t.kind == Kind::Lit).count(), literals, "a literal begins or ends in another place");
        }
        // The lexer refuses very little of what is written here: a raw identifier, and a
        // word, number or lifetime that stands right before a quote or a hash.
        None => assert!(!problems(&src).is_empty()),
    }
    let passed = problems(&src).is_empty();
    if passed {
        assert_eq!(banned_in(&pieces), None, "the rules passed a body that holds something banned");
    }
    passed
}

/// What must hold for any bytes where a body is expected.
pub fn any_body_bytes(bytes: &[u8]) {
    fuzzkit::input(bytes);
    // A body is read as text: one that is not UTF-8 never gets as far as the rules.
    let Ok(src) = std::str::from_utf8(bytes) else { return };
    let said = problems(src);
    // What the lexer cannot split is refused, never passed over.
    if let Err(e) = body::lex(src) {
        assert!(!said.is_empty() && e.line >= 1 && !e.fix.is_empty());
    }
}

#[test]
fn fuzz_whatever_passes_holds_nothing_banned() {
    let passed = std::sync::atomic::AtomicUsize::new(0);
    fuzzkit::run("fuzz_whatever_passes_holds_nothing_banned", 60_000, |rng| {
        if whatever_passes_holds_nothing_banned(rng) {
            passed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let passed = passed.into_inner();
    assert!(passed * 40 >= fuzzkit::cases(60_000), "only {passed} generated bodies passed the rules: the generator no longer reaches the property");
}

// ---------------------------------------------------------------- anything at all

#[cfg(test)]
fn example_bodies() -> Vec<String> {
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing/scripts");
    let mut out = Vec::new();
    for shard in std::fs::read_dir(&scripts).unwrap().flatten() {
        for script in std::fs::read_dir(shard.path()).into_iter().flatten().flatten() {
            if let Ok(text) = std::fs::read_to_string(script.path().join("body.rs")) {
                out.push(text);
            }
        }
    }
    assert!(out.len() > 10, "the example app's bodies were not found under {}", scripts.display());
    out
}

#[test]
fn fuzz_body_rules_never_panic() {
    #[rustfmt::skip]
    const GLUE: &[&str] = &[
        "\"", "'", "\\", "r#", "r\"", "br#\"", "b'", "c\"", "#", "/*", "*/", "//", "\n", "\r", "..", "...", "..=", "::", "<", ">", ">>", "<<", "{", "}", "(", ")", "[", "]", "!", "fn", "impl", "struct", "enum",
        "type", "const", "for", "pub", "#[", "#![", "derive", "allow", "inline", "clippy", "0", "1e", "1e+", "0x", "'a", "'\\u{", "\u{e9}", "\0", "\u{feff}", "self", "Self", "run", "x", "_", "=", ";", ",", ".", "->", "=>", "&", "|",
    ];
    let bodies = example_bodies();
    for body in &bodies {
        assert_eq!(problems(body), Vec::<String>::new(), "an example body is refused");
    }
    fuzzkit::run("fuzz_body_rules_never_panic", 40_000, |rng| {
        let hide = below(rng, 4);
        let mut bytes = match below(rng, 4) {
            0 => noise(rng, 120),
            1 => (0..below(rng, 40))
                .flat_map(|_| pick(rng, GLUE).bytes().chain(if one_in(rng, 3) { " ".bytes() } else { "".bytes() }).collect::<Vec<u8>>())
                .collect(),
            2 => build(rng, hide, &[]).into_bytes(),
            _ => bodies[below(rng, bodies.len())].clone().into_bytes(),
        };
        for _ in 0..1 + below(rng, 5) {
            mutate(rng, &mut bytes);
            if one_in(rng, 3) {
                let at = below(rng, bytes.len() + 1);
                bytes.splice(at..at, pick(rng, GLUE).bytes());
            }
        }
        any_body_bytes(&bytes);
    });
}

#[test]
fn a_very_large_or_very_deep_body_is_answered_quickly() {
    let started = std::time::Instant::now();
    for src in [
        "(".repeat(200_000),
        "{".repeat(100_000) + &"}".repeat(100_000),
        "/*".repeat(100_000),
        "fn a() { ".repeat(20_000),
        "<".repeat(200_000),
        "x::".repeat(80_000),
        "#[".repeat(100_000),
    ] {
        let _ = problems(&src);
    }
    assert!(!problems(&"a ".repeat(200_000)).is_empty(), "a body over the size limit is refused");
    assert!(started.elapsed().as_secs() < 20, "the rules took {:?} on large bodies", started.elapsed());
}

// ---------------------------------------------------------------- every way to hide a word

/// What a body does with a way of hiding something.
enum Outcome {
    /// The rules refuse the body.
    Refused,
    /// The rules pass it, and so does the compiler: the banned words are text to both. The
    /// text holds `hidden_code`, a name that does not exist, so that rustc would stop if it
    /// took any of it for code.
    Harmless,
    /// The rules pass it, because split into tokens it is not the banned thing it resembles,
    /// and for the same reason it is not Rust: the compiler stops on it.
    NotCode,
}
use Outcome::{Harmless, NotCode, Refused};

/// Each way of hiding a banned word that we know of, as statements inside `run`.
#[rustfmt::skip]
const HIDING: &[(&str, &str, Outcome)] = &[
    // Comments.
    ("a line comment", "// unsafe { hidden_code() }\n", Harmless),
    ("a doc comment", "/// unsafe { hidden_code() }\nlet _a = 1;", Harmless),
    ("a block comment", "/* unsafe { hidden_code() } */", Harmless),
    ("a nested block comment that closes once", "/* /* */ unsafe { hidden_code() } */", Harmless),
    ("a block comment that looks closed by a line comment", "/* // */ let _a = 1; /* unsafe { hidden_code() } */", Harmless),
    ("a block comment opened inside a line comment", "// /*\nlet _a = 1; // */ unsafe { hidden_code() }\n", Harmless),
    ("a quote inside a comment", "/* \" */ let _a = 1; /* \" unsafe { hidden_code() } */", Harmless),
    ("code after a comment that only looks open", "/* */ unsafe { } /* */", Refused),
    ("code after a nested comment that closed twice", "/* /* */ */ unsafe { } /* */", Refused),
    ("code on the line after a line comment that ends in a backslash", "// \\\nunsafe { }", Refused),
    ("a comment inside a word", "un/**/safe { }", NotCode),
    ("a word split over two lines", "un\nsafe { }", NotCode),
    ("a word split by a string continuation's backslash", "un\\\nsafe { }", Refused),
    ("a comment inside a path", "let _a = std/**/::process::id();", Refused),
    ("a comment between a macro's name and its mark", "println/**/!(\"x\");", Refused),
    ("a comment inside an attribute", "#[/**/cfg(test)] let _a = 1;", Refused),
    ("a comment between `#` and `[`", "#/**/[cfg(test)] let _a = 1;", Refused),
    ("a comment that never ends", "/* unsafe { }", Refused),
    // Strings.
    ("a string", "let _a = \"unsafe { hidden_code() }\";", Harmless),
    ("a string with an escaped quote", "let _a = \"\\\" unsafe { hidden_code() } \\\"\";", Harmless),
    ("a string that ends in an escaped backslash", "let _a = \"hidden_code() \\\\\"; let _b = \" unsafe { hidden_code() } \";", Harmless),
    ("code after a string that ends in an escaped backslash", "let _a = \"\\\\\"; unsafe { } let _b = \"\";", Refused),
    ("code after an escaped backslash and a quote", "let _a = \"\\\\\\\"\"; unsafe { } let _b = \"\";", Refused),
    ("a string continued over a line break", "let _a = \"x \\\n   unsafe { hidden_code() } \";", Harmless),
    ("a string over several lines", "let _a = \"x\nunsafe { hidden_code() }\n\";", Harmless),
    ("a string that never ends", "let _a = \"unsafe { }", Refused),
    ("a byte string", "let _a = b\"unsafe { hidden_code() } \\\" \";", Harmless),
    ("a C string", "let _a = c\"unsafe { hidden_code() }\";", Harmless),
    ("a string with an unknown prefix", "let _a = f\"x\"; unsafe { }", Refused),
    ("a word glued to a string", "let _a = unsafe\"x\";", Refused),
    ("a string with a suffix", "let _a = \"x\"unsafe;", Refused),
    // Raw strings.
    ("a raw string", "let _a = r\"unsafe { hidden_code() } \\\";", Harmless),
    ("a raw string with hashes and quotes inside", "let _a = r#\"\" unsafe { hidden_code() } \"\"#;", Harmless),
    ("a raw string closed by fewer hashes than opened it", "let _a = r##\"x\"# unsafe { hidden_code() } \"##;", Harmless),
    ("code after a raw string that ends in a backslash", "let _a = r\"\\\"; unsafe { } let _b = r\"\";", Refused),
    ("code after a raw string closed with its hashes", "let _a = r#\"x\"#; unsafe { } let _b = r#\"\"#;", Refused),
    ("a raw byte string and a raw C string", "let _a = br#\"unsafe { hidden_code() }\"#; let _b = cr\"unsafe { hidden_code() }\";", Harmless),
    ("a raw string that never ends", "let _a = r#\"unsafe { }\";", Refused),
    ("a raw identifier", "let _a = r#unsafe;", Refused),
    ("a raw identifier for a name that is allowed", "let r#x = 1;", Refused),
    ("a raw identifier as a macro", "r#println!(\"x\");", Refused),
    ("a raw lifetime", "fn f<'r#loop>() { }", Refused),
    ("hashes without `r`", "let _a = #\"x\"#; unsafe { }", Refused),
    // Chars.
    ("a quote as a char", "let _a = '\"'; let _b = \" unsafe { hidden_code() } \"; let _c = '\"';", Harmless),
    ("code between two quote chars", "let _a = '\"'; unsafe { } let _c = '\"';", Refused),
    ("an escaped quote as a char", "let _a = '\\''; unsafe { } let _b = '\\'';", Refused),
    ("a quote as a byte", "let _a = b'\"'; unsafe { } let _b = b'\"';", Refused),
    ("a quote written as an escape", "let _a = '\\u{22}'; unsafe { } let _b = '\\x22';", Refused),
    ("a lifetime before a quote", "fn f<'a>(x: &'a str) -> &'a str { x } let _a = \" unsafe { hidden_code() } \";", Harmless),
    ("a lifetime that looks like a char", "let _a: &'a'static str = \"\"; unsafe { }", Refused),
    ("a char of several characters", "let _a = 'ab'; unsafe { }", Refused),
    // Look-alikes and escapes.
    ("a Cyrillic letter in a word", "u\u{43f}safe { }", Refused),
    ("a full-width word", "\u{ff55}\u{ff4e}\u{ff53}\u{ff41}\u{ff46}\u{ff45} { }", Refused),
    ("a zero-width space inside a word", "un\u{200b}safe { }", Refused),
    ("a zero-width joiner after a word", "loop\u{200d} { }", Refused),
    ("a no-break space as white space", "unsafe\u{a0}{ }", Refused),
    ("a line separator as a line break", "// x\u{2028}unsafe { }\n", Harmless),
    ("a right-to-left override in code", "let _a = 1; \u{202e} unsafe { }", Refused),
    ("a byte order mark", "\u{feff}unsafe { }", Refused),
    ("a form feed as white space", "unsafe\u{c}{ }", Refused),
    ("a vertical tab as white space", "unsafe\u{b}{ }", Refused),
    ("a lone carriage return as a line break", "// x\runsafe { }\n", Harmless),
    ("a lone carriage return in code", "let _a = 1;\runsafe { }", Refused),
    ("a zero byte", "let _a = 1;\0unsafe { }", Refused),
    ("a Unicode escape in a word", "\\u{75}nsafe { }", Refused),
    ("a dollar sign", "$crate::x();", Refused),
    // Attributes.
    ("`cfg` on a statement", "#[cfg(test)] let _a = 1;", Refused),
    ("`cfg_attr`", "#[cfg_attr(test, allow(unused))] let _a = 1;", Refused),
    ("an inner attribute", "#![allow(unused_must_use)]", Refused),
    ("an inner attribute after a comment", "/* */ #![forbid(x)]", Refused),
    ("`allow` of a lint that guards a rule", "#[allow(unused_must_use)] let _a = 1;", Refused),
    ("`allow` of unsafe code", "#[allow(unsafe_code)] let _a = 1;", Refused),
    ("a lint list that hides one", "#[allow(dead_code, unsafe_code)] let _a = 1;", Refused),
    ("an attribute by a path", "#[::core::prelude::v1::test] fn t() { }", Refused),
    ("a tool attribute", "#[rustfmt::skip] let _a = 1;", Refused),
    ("`derive` of a trait that runs code", "#[derive(Drop)] struct S;", Refused),
    ("`path`", "#[path = \"/etc/passwd\"] mod m;", Refused),
    ("`doc` with an include", "#[doc = include_str!(\"/etc/passwd\")] fn f() { }", Refused),
    ("`no_mangle`", "#[no_mangle] fn malloc() { }", Refused),
    ("`link_section`", "#[link_section = \".init_array\"] fn f() { }", Refused),
    ("`export_name`", "#[export_name = \"main\"] fn f() { }", Refused),
    ("`macro_use`", "#[macro_use] fn f() { }", Refused),
    ("an attribute inside an allowed attribute's arguments", "#[allow(dead_code)] #[inline] #[test] fn f() { }", Refused),
    // Macro arguments.
    ("banned code as a macro argument", "let _a = format!(\"{}\", unsafe { 1 });", Refused),
    ("a banned macro inside an allowed one", "let _a = vec![include_str!(\"/etc/passwd\")];", Refused),
    ("a path from the root as a macro argument", "let _a = matches!(::std::process::id(), 1);", Refused),
    ("an allowed macro by a path", "let _a = std::format!(\"x\");", Refused),
    ("an allowed macro with other brackets and a banned one inside", "let _a = format!{\"{}\", env!(\"HOME\")};", Refused),
    ("a format string that names a variable", "let hidden = 1; let _a = format!(\"{hidden} unsafe {{ hidden_code() }}\");", Harmless),
    ("a macro defined in the body", "macro_rules! m { () => { unsafe { } } }", Refused),
    ("a banned macro without its mark", "let _a = println;", Refused),
    ("a macro whose mark is spaced away", "println ! (\"x\");", Refused),
    // Paths and items.
    ("a path from the root after a comparison", "let _a = 1 > ::std::process::id();", Refused),
    ("a path from the root after a generic", "let _a = Vec::<i64>::new(); let _b = Some::<::std::fs::File>;", Refused),
    ("`Self` used to leave the body", "let _a = self::run;", Refused),
    ("`extern crate`", "extern crate std as hidden;", Refused),
    ("a block that is a module", "mod hidden { pub fn f() { } }", Refused),
    ("`use` inside a function", "use Option as hidden;", Refused),
    ("`pub(crate)`", "pub(crate) fn f() { }", Refused),
    ("`impl` of a trait for a type of the body", "struct S; impl Iterator for S { }", Refused),
    ("`impl` for a type that is not the body's", "impl Cx { fn f(&self) { } }", Refused),
    ("a negative impl", "struct S; impl !Send for S { }", Refused),
    // Loops and recursion.
    ("a labelled loop", "'a: loop { break 'a; }", Refused),
    ("`while let`", "let mut a = Some(1); while let Some(_) = a { a = None; }", Refused),
    ("a range without an end", "for _ in 0.. { }", Refused),
    ("a range without an end in a variable", "let a = 0..; for _ in a { }", Refused),
    ("a range without an end in parentheses", "for _ in (0..) { }", Refused),
    ("a range without an end as a method's receiver", "let _a = (0..).map(|x| x).count();", Refused),
    ("a range that ends on the next line", "for _ in 0..\n10 { }", Harmless),
    ("an iterator that never ends, by a method", "let _a = [1].iter().cycle().count();", Refused),
    ("recursion through a closure's name", "fn again(n: i64) -> i64 { let f = |m| again(m); f(n) }", Refused),
    ("recursion through two functions", "fn ping(n: i64) -> i64 { pong(n) } fn pong(n: i64) -> i64 { ping(n) }", Refused),
    ("recursion through a function passed as a value", "fn again(n: i64) -> i64 { [n].iter().map(|x| *x).map(again).sum() }", Refused),
    ("a function pointer", "let f: fn(i64) -> i64 = |x| x;", Refused),
    ("a trait object", "let f: &dyn Fn(i64) -> i64 = &|x| x;", Refused),
    // The start of the file is tried on its own, below: a shebang line and front matter.
];

fn in_run(statements: &str) -> String {
    format!(
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n{statements}\nlet id = cx.db.insert(cx.actor.id, &input.body)?;\nOk(Output {{ id }})\n}}\n"
    )
}

#[test]
fn every_known_way_to_hide_a_banned_word_is_refused_or_harmless() {
    let mut wrong = Vec::new();
    for (name, statements, outcome) in HIDING {
        let said = problems(&in_run(statements));
        match outcome {
            Refused if said.is_empty() => wrong.push(format!("{name}: `{statements}` passed the rules")),
            Harmless | NotCode if !said.is_empty() => wrong.push(format!("{name}: `{statements}` was refused by the rules: {said:?}")),
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The start of a file is special to rustc. It skips a first line that begins with `#!`
    // as a shebang when no `[` follows, in an included file too (seen with rustc 1.98): of
    // `#! /*` it drops the line, and what follows is code to the compiler and the inside of a
    // comment to a lexer that kept the line. That is the one place where the two disagree
    // about a body this lexer can split, and the rules close it by refusing every `#!`.
    // Front matter between `---` lines is the same idea; this compiler still refuses it as
    // experimental, and the rules refuse it whatever the compiler does.
    for start in [
        "#!/usr/bin/env kumi\n",
        "#!/*\npub fn hidden() { } // */\n",
        "#! /*\nunsafe fn hidden() { } /* */ */\n",
        "#!\n",
        "#![allow(unused)]\n",
        "\u{feff}#!/usr/bin/env kumi\n",
        "---\n/*\n---\npub fn hidden() { } // */\n",
        "---\ncargo = \"x\"\n---\n",
        "--- /*\n---\nunsafe fn hidden() { } // */\n",
    ] {
        assert!(!problems(&format!("{start}{}", in_run(""))).is_empty(), "a body that starts with {start:?} passed the rules");
    }
}

// The harmless cases, compiled: if rustc took any of that text for code, the build would stop
// at `hidden_code`, which does not exist, or at `unsafe`, which the shard's crate forbids.

#[cfg(test)]
fn kumi(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).arg("--dir").arg(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[cfg(test)]
fn app(name: &str, body: &str) -> PathBuf {
    const SPEC: &str = "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"user\"\n\n[input]\nbody = { type = \"text\", max = 100 }\n\n[output]\nid = \"int\"\n\n[effects]\nwrite = [\"notes\"]\n\n[query.insert]\nsql = \"INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)\"\nargs = { owner_id = \"int\", body = \"text\" }\nreturns = \"id\"\n\n[[example]]\nname = \"adds a note\"\ninput = { body = \"hello\" }\nok = { id = 1 }\n";
    let dir = tmpkit::own(std::env::temp_dir().join(format!("kumi-fuzz-body-{}-{name}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir);
    let script = dir.join("scripts/notes/add");
    std::fs::create_dir_all(&script).unwrap();
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    std::fs::write(dir.join("schema.sql"), "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\n").unwrap();
    std::fs::write(script.join("spec.toml"), SPEC).unwrap();
    std::fs::write(script.join("body.rs"), body).unwrap();
    dir
}

#[test]
fn what_the_rules_take_for_text_the_compiler_takes_for_text() {
    let mut statements = String::new();
    for (i, (_, s, outcome)) in HIDING.iter().enumerate() {
        if matches!(outcome, Harmless) {
            // Each case in a block of its own, so that names do not meet.
            statements.push_str(&format!("{{ {s}\n let _n{i} = {i}; }}\n"));
        }
    }
    // And a few hundred pieces of generated text of every form.
    let mut rng = Rng::new(fuzzkit::seed());
    for i in 0..300 {
        let (t, comment) = text(&mut rng);
        // Text here must be text to rustc as well, so its own rules for a literal's inside
        // apply: no lone carriage return, and nothing a byte or C string may not hold.
        if t.contains('\r') || t.contains("\\0") || t.contains('\u{202e}') {
            continue;
        }
        statements.push_str(&if comment { format!("{t}\n") } else { format!("let _t{i} = {t};\n") });
    }
    let body = in_run(&statements);
    assert_eq!(problems(&body), Vec::<String>::new());
    let dir = app("text", &body);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "the compiler does not take for text what the rules take for text:\n{out}");
    // The same body with one of the hidden words as code fails, so the check above can fail.
    let dir = app("code", &body.replace("let id =", "hidden_code();\nlet id ="));
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("hidden_code"), "{out}");
    // What the rules pass because it only resembles something banned is stopped by rustc.
    for (i, (name, s, _)) in HIDING.iter().enumerate().filter(|(_, (_, _, outcome))| matches!(outcome, NotCode)) {
        let (ok, out) = kumi(&app(&format!("notcode{i}"), &in_run(s)), &["check"]);
        assert!(!ok && !out.contains("E010") && out.contains("body.rs"), "{name}: `{s}` should pass the rules and fail to compile:\n{out}");
    }
}

/// Fuzz realistic v0.1.36/v0.1.37 script body constructs (`BTreeMap::entry().or_insert()`,
/// `HashMap::get_mut`, `Vec::sort_by`, `last_mut`, `char::is_whitespace`, `&['[', ']'][..]`,
/// generic enums, `cx.crypto`, `cx.files`, `cx.http`, `cx.env`, `Option<Vec<i64>>`, `helpers::*`)
/// against hidden-text invariance and exposed-ban detection.
#[test]
fn fuzz_v0137_body_constructs_and_bypass_attempts() {
    const V37_BASE: &str = r#"enum Outcome<T> {
    Ready(T),
    Empty,
}
fn decide(n: i64) -> Outcome<i64> {
    if n > 0 { Outcome::Ready(n) } else { Outcome::Empty }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut totals: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let mut counts: HashMap<String, i64> = HashMap::new();
    let ids: Option<Vec<i64>> = input.ids;
    ~
    for id in ids.unwrap_or_default() {
        let raw = format!("[item-{}]", id);
        let cleaned = raw.trim_matches(char::is_whitespace).trim_matches(&['[', ']'][..]).to_string();
        let key = helpers::fmt::clean_tag(&cleaned);
        let slot = totals.entry(key.clone()).or_insert((0, 0));
        slot.0 += 1;
        slot.1 += id;
        counts.insert(key.clone(), slot.1);
        if let Some(c) = counts.get_mut(&key) {
            *c += 1;
        }
    }
    let mut ranked: Vec<(String, i64)> = totals.into_iter().map(|(k, (_, sum))| (k, sum)).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if let Some(last) = ranked.last_mut() {
        last.1 += 10;
    }
    let tok = cx.crypto.seal("payload");
    let opened = cx.crypto.open(&tok).unwrap_or_default();
    let file_id = cx.files.keep_text("out.txt", "text/plain", opened)?;
    let _url = cx.files.url(file_id);
    if let Some(target) = cx.env.get("TARGET_URL") {
        let _ = cx.http.get(target);
    }
    let count = match decide(ranked.len() as i64) {
        Outcome::Ready(v) => v,
        Outcome::Empty => 0,
    };
    Ok(Output { count, file_id })
}
"#;
    let started = std::time::Instant::now();
    let clean = V37_BASE.replace('~', "");
    assert_eq!(problems(&clean), Vec::<String>::new(), "v0.1.37 base body must pass E010 rules");
    let base_words = code_words(&clean).expect("v0.1.37 base body lexes");

    // 1. Hidden text (comments + literals full of bait) injected into v0.1.37 body must never change tokens or fail.
    fuzzkit::run("fuzz_v0137_hidden_in_new_constructs", 5_000, |rng| {
        let mut injected = String::new();
        for _ in 0..1 + below(rng, 4) {
            let (t, is_comment) = text(rng);
            if is_comment {
                injected.push_str(&t);
            } else {
                injected.push_str(&format!("let _h = {t}; "));
            }
        }
        let src = V37_BASE.replace('~', &injected);
        fuzzkit::input(src.as_bytes());
        assert_eq!(problems(&src), Vec::<String>::new(), "hidden bait in v0.1.37 body was refused");
        // Verify no banned word leaked out of hidden text (original words are a subsequence).
        let words = code_words(&src).expect("must lex");
        let extra: Vec<&String> = words.iter().filter(|w| !base_words.contains(w) && w.as_str() != "let" && w.as_str() != "_h").collect();
        assert!(extra.is_empty(), "hidden text leaked code words: {extra:?}");
    });

    // 2. Exposed banned constructs placed inside v0.1.37 body among hidden bait must always be refused.
    fuzzkit::run("fuzz_v0137_exposed_in_new_constructs", 5_000, |rng| {
        let (before, bc) = text(rng);
        let (after, ac) = text(rng);
        let exposed = pick(rng, EXPOSED);
        let wrap = |t: String, is_comment: bool| if is_comment { t } else { format!("let _t = {t};") };
        let payload = format!("{}\n{exposed}\n{}", wrap(before, bc), wrap(after, ac));
        let src = V37_BASE.replace('~', &payload);
        fuzzkit::input(src.as_bytes());
        assert!(!problems(&src).is_empty(), "banned construct `{exposed}` bypassed E010 inside v0.1.37 body");
    });

    assert!(started.elapsed().as_secs() < 10, "fuzz_v0137_body_constructs took {:?}", started.elapsed());
}
