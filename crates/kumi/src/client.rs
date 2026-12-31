//! `kumi client ts|swift|kotlin`: a typed client generated from the specs. One function per
//! script that has a route, with its input, output and errors as types of the language, the
//! session cookie kept by the client, and a subscription for every live page.
//!
//! The output depends on the specs and on nothing else (no time, no version, no path), so it
//! can be committed and compared. It is plain and repetitive on purpose.
use crate::spec::{App, Col, Field, Kind, OutTy, Seg, Spec, Ty, camel};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub mod kotlin;
pub mod swift;
mod ts;

/// The errors every call can come back with, whatever the script declares.
pub const BUILTIN: [&str; 4] = ["invalid", "unauthorized", "forbidden", "bad_request"];

/// What the server answers for a call over a script's `limit`. Only scripts that have a
/// limit get it as a named error.
pub const RATE_LIMITED: &str = "rate_limited";

/// One script as a client sees it.
pub struct Script<'a> {
    pub spec: &'a Spec,
    /// `InvoicesAddLine`: the prefix of its types.
    pub ty: String,
    /// `invoicesAddLine`: its function.
    pub func: String,
    /// The declared errors, then the built-in ones, `rate_limited` for a script with a
    /// `limit`, then the catch-all.
    pub errors: Vec<String>,
    /// What a failure that is none of the others is called: `unexpected`, or `unexpected_`
    /// when the script declares an error of that name itself.
    pub catch_all: String,
    /// The row types its output uses: (type name, columns).
    pub rows: Vec<(String, &'a [Col])>,
    /// A page that pushes: it gets a `watch` function too.
    pub live: bool,
}

impl Script<'_> {
    pub fn is_page(&self) -> bool {
        self.spec.kind == Kind::Page
    }
    /// The input fields that are not part of the path.
    pub fn rest(&self) -> Vec<&Field> {
        self.spec.input.iter().filter(|f| !self.spec.path.iter().any(|g| matches!(g, Seg::Param(p) if p == &f.name))).collect()
    }
    /// `invoices/add_line · POST /invoices/:id/lines · user`
    pub fn headline(&self) -> String {
        format!("{} · {} {} · {}", self.spec.id, self.spec.method, route(self.spec), self.spec.actor.shown())
    }
    /// The type of an output field's row.
    pub fn row_ty(&self, query: &str) -> String {
        format!("{}{}Row", self.ty, camel(query))
    }
}

/// `/invoices/:id/lines`
pub fn route(s: &Spec) -> String {
    let p: String = s
        .path
        .iter()
        .map(|g| match g {
            Seg::Lit(l) => format!("/{l}"),
            Seg::Param(p) => format!("/:{p}"),
        })
        .collect();
    if p.is_empty() { "/".to_string() } else { p }
}

/// `InvoicesAddLine` → `invoicesAddLine`
pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_ascii_lowercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

/// `not_a_draft` → `notADraft`
pub fn lower_camel(s: &str) -> String {
    lower_first(&camel(s))
}

/// Text as a string literal of TypeScript, Swift or Kotlin. `dollar` is set for Kotlin: it also
/// escapes `$`, which starts a template there, and writes a control character as `\u0001`,
/// the only form Kotlin reads (TypeScript and Swift read `\u{0001}`, which Kotlin does not).
pub fn quote(s: &str, dollar: bool) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '$' if dollar => o.push_str("\\$"),
            c if (c as u32) < 0x20 && dollar => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{{{:04x}}}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// A doc sentence that cannot end a comment or start a new line.
pub fn doc_line(s: &str) -> String {
    // Neither end of a block comment survives: `*/` would close the comment the line stands
    // in, and `/*` would open one inside it where block comments nest (Kotlin, Swift).
    s.replace("*/", "* /").replace("/*", "/ *").replace(['\n', '\r'], " ")
}

/// Every script with a route, in the order of the app (by shard, then by name).
pub fn scripts(app: &App) -> Result<Vec<Script<'_>>, String> {
    let mut out = Vec::new();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut claim = |name: String, id: &str| match names.insert(name.clone(), id.to_string()) {
        Some(other) => Err(format!(
            "scripts `{other}` and `{id}` both give the client the name `{name}`\n  fix: rename one of the two scripts (a client name is the shard and the script name joined, without underscores)"
        )),
        None => Ok(()),
    };
    for s in app.specs.iter().filter(|s| s.kind != Kind::Job) {
        let ty = camel(&format!("{}_{}", s.shard, s.name));
        let mut errors: Vec<String> = s.errors.iter().map(|(n, _)| n.clone()).collect();
        for b in BUILTIN {
            if !errors.iter().any(|e| e == b) {
                errors.push(b.to_string());
            }
        }
        // A script with a `limit` can also answer `rate_limited` (429), before it runs.
        if s.limit.is_some() && !errors.iter().any(|e| e == RATE_LIMITED) {
            errors.push(RATE_LIMITED.to_string());
        }
        let catch_all = if errors.iter().any(|e| e == "unexpected") { "unexpected_" } else { "unexpected" }.to_string();
        errors.push(catch_all.clone());
        let mut rows: Vec<(String, &[Col])> = Vec::new();
        for f in &s.output {
            if let OutTy::Row(q) | OutTy::OptRow(q) | OutTy::Rows(q) = &f.ty {
                let name = format!("{ty}{}Row", camel(q));
                if !rows.iter().any(|(n, _)| n == &name) {
                    let cols = s.queries.iter().find(|x| &x.name == q).map(|x| x.cols.as_slice()).unwrap_or(&[]);
                    rows.push((name, cols));
                }
            }
        }
        for n in ["Input", "Output", "Error"] {
            claim(format!("{ty}{n}"), &s.id)?;
        }
        for (n, _) in &rows {
            claim(n.clone(), &s.id)?;
        }
        out.push(Script { spec: s, func: lower_first(&ty), ty, errors, catch_all, rows, live: s.live || !s.watch.is_empty() });
    }
    Ok(out)
}

/// The languages, each with the file it writes.
pub fn generate(app: &App, lang: &str) -> Result<(&'static str, String), String> {
    let list = scripts(app)?;
    match lang {
        "ts" | "typescript" => Ok(("client.ts", ts::generate(app, &list))),
        "swift" => Ok(("Client.swift", swift::generate(app, &list))),
        "kotlin" | "kt" => Ok(("Client.kt", kotlin::generate(app, &list))),
        other => Err(format!("unknown client language `{other}`\n  fix: kumi client ts, kumi client swift or kumi client kotlin")),
    }
}

/// Write a generated file, creating its folder. Left alone when it already says the same.
pub fn write(path: &Path, content: &str) -> Result<(), String> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}

/// A path as the user gave it, or under the app when they gave none.
pub fn shown(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string()
}

pub fn command(root: &Path, rest: &[String], out: Option<&Path>, json: bool) -> i32 {
    let Some(lang) = rest.first() else {
        eprintln!("usage: kumi client ts|swift|kotlin [--out <dir>]");
        return 2;
    };
    let (app, _) = match crate::load(root, json).and_then(|l| l.whole_app(json)) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let (file, text) = match generate(&app, lang) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("kumi: {e}");
            return if e.starts_with("unknown client language") { 2 } else { 1 };
        }
    };
    let folder = match lang.as_str() {
        "typescript" => "ts",
        "kt" => "kotlin",
        l => l,
    };
    let dir: PathBuf = out.map(Path::to_path_buf).unwrap_or_else(|| root.join("clients").join(folder));
    let path = dir.join(file);
    if let Err(e) = write(&path, &text) {
        eprintln!("kumi: {e}");
        return 1;
    }
    let n = app.specs.iter().filter(|s| s.kind != Kind::Job).count();
    let live = app.specs.iter().filter(|s| s.kind == Kind::Page && (s.live || !s.watch.is_empty())).count();
    println!("kumi client: wrote {} · {n} scripts, {live} live", shown(root, &path));
    0
}

/// The type of a scalar in each language, for the generators' tables.
pub fn scalar(ty: Ty, int: &'static str, float: &'static str, text: &'static str, bool_: &'static str, json: &'static str) -> &'static str {
    match ty {
        Ty::Int => int,
        Ty::Float => float,
        // Dates, times and UUIDs travel as their text.
        Ty::Text | Ty::Date | Ty::DateTime | Ty::Uuid => text,
        Ty::Json => json,
        Ty::Bool => bool_,
        // A file has a type of each client's own (`KumiFile`), named where inputs are written.
        Ty::File => "KumiFile",
        // Named by the generators where a field has a declared type (`nested_ty`).
        Ty::Nested => "KumiNested",
    }
}

/// The name a declared type of a script has in a client: the script's own type name before
/// it, since two scripts may each declare a `Line`.
pub fn nested_ty(script_ty: &str, name: &str) -> String {
    format!("{script_ty}{name}")
}

#[cfg(test)]
mod tests {
    use super::quote;

    const ODD: &str = "a\u{1}b\u{1f}c$d\"e\\f\ng";

    #[test]
    fn a_control_character_is_written_the_way_each_language_reads_it() {
        assert_eq!(quote(ODD, false), r#""a\u{0001}b\u{001f}c$d\"e\\f\ng""#);
        assert_eq!(quote(ODD, true), r#""a\u0001b\u001fc\$d\"e\\f\ng""#);
    }

    #[test]
    fn doc_line_neutralizes_nested_and_closing_block_comments_and_newlines() {
        assert_eq!(super::doc_line("a /* b */ c\nd\re"), "a / * b * / c d e");
    }

    #[test]
    fn swift_and_kotlin_keywords_are_backtick_escaped() {
        for kw in ["default", "class", "repeat", "init"] {
            assert_eq!(super::swift::ident(kw), format!("`{kw}`"));
        }
        for kw in ["object", "val", "when", "in", "fun"] {
            assert_eq!(super::kotlin::ident(kw), format!("`{kw}`"));
        }
        assert_eq!(super::swift::case("default"), "`default`");
        assert_eq!(super::swift::case("not_a_draft"), "notADraft");
        assert_eq!(super::kotlin::constant("default"), "DEFAULT");
    }

    /// The Kotlin form, given to a Kotlin compiler (`KUMI_KOTLINC`, else `kotlinc` on the
    /// PATH) and run: the literal is the text it was made from. Kotlin does not read
    /// `\u{0001}`, which this used to write.
    #[test]
    fn kotlin_reads_the_literal_back_as_the_text() {
        let kotlinc = std::env::var("KUMI_KOTLINC").ok().filter(|k| !k.is_empty()).unwrap_or_else(|| "kotlinc".to_string());
        let has = |tool: &str, arg: &str| std::process::Command::new(tool).arg(arg).output().is_ok_and(|o| o.status.success());
        if !has(&kotlinc, "-version") || !has("java", "-version") {
            eprintln!("skipped: kotlinc not found (KUMI_KOTLINC=<path of a kotlinc> names one that is not on the PATH)");
            return;
        }
        let dir = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-quote-kotlin-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let codes: Vec<String> = ODD.chars().map(|c| (c as u32).to_string()).collect();
        let source = format!(
            "fun main() {{\n    val text = {}\n    val want = intArrayOf({})\n    val got = text.map {{ it.code }}.toIntArray()\n    if (!got.contentEquals(want)) {{\n        println(\"got \" + got.joinToString(\",\"))\n        kotlin.system.exitProcess(1)\n    }}\n    println(\"same\")\n}}\n",
            quote(ODD, true),
            codes.join(", ")
        );
        std::fs::write(dir.join("Quote.kt"), source).unwrap();
        let run = |tool: &str, args: &[&str]| {
            let out = std::process::Command::new(tool).args(args).current_dir(&dir).output().unwrap();
            (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
        };
        let (ok, out) = run(&kotlinc, &["Quote.kt", "-Werror", "-include-runtime", "-d", "quote.jar"]);
        assert!(ok, "kotlinc does not compile the literal:\n{out}");
        let (ok, out) = run("java", &["-jar", "quote.jar"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok && out.contains("same"), "{out}");
    }
}
