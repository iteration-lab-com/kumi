//! `kumi show all`: what an app holds, in one answer an agent gets to see whole.
//!
//! The tools agents run commands with cut a long output, many of them in its middle and from
//! about ten thousand characters on, so an overview that prints everything loses the part
//! that matters and the files are read again one by one. This one says less about more as the
//! app grows: it starts from a list of what there is, and spends what is left of `FITS` on
//! files in full, first of all one script of each kind to write the next one like. What it
//! leaves out it names, with where to find it. `--full` prints everything.
use crate::spec::{self, App, Kind, Spec};
use std::fmt::Write;
use std::path::Path;

/// The most bytes an overview takes. Ten thousand is where the shortest limit seen lies, and
/// the tool's own words around the output count too.
pub const FITS: usize = 9_500;
/// Where greedy expansion stops in an app that does not fit whole: once the schema, every
/// script's contract, and one model script of each kind are shown, extra scripts and examples
/// are only added while the overview stays within this tighter budget so agent turns stay cheap.
/// Showing most of an app saves no reads, showing all of it does: an app that fits is shown whole.
const EXTRA_FITS: usize = 3_400;
/// A seed or the layouts up to this many bytes are shown wherever the overview has room for them
/// (`FITS`), not only in a small one: opening the file costs a turn, more than its text does.
const SMALL: usize = 1_600;
/// A view longer than this is named, not shown: long pages of HTML teach little about the app.
const VIEW: usize = 1_500;
/// Where a line of a `kumi.toml` that is not shown as it is written ends.
const LINE: usize = 120;
/// How many of the examples left out are named.
const NAMED: usize = 6;

/// How a script calls and is called, on one line.
fn route(s: &Spec) -> String {
    if s.kind == Kind::Job {
        return format!("JOB {}", s.schedule.as_deref().unwrap_or("(queued)"));
    }
    let path: String = s
        .path
        .iter()
        .map(|g| match g {
            spec::Seg::Lit(l) => format!("/{l}"),
            spec::Seg::Param(p) => format!("/:{p}"),
        })
        .collect();
    format!("{} {}", s.method, if path.is_empty() { "/" } else { &path })
}

/// A script's contract on one line.
pub fn line(s: &Spec) -> String {
    let field = |f: &spec::Field| {
        let ty = if f.list { format!("list:{}", f.ty.name()) } else { f.ty.name().to_string() };
        format!("{}:{ty}{}", f.name, if f.optional { "?" } else { "" })
    };
    let mut o = format!("  {} | {} | actor={}", s.id, route(s), s.actor.shown());
    // What a script has none of is left out.
    let mut part = |what: &str, names: Vec<String>| {
        if !names.is_empty() {
            let _ = write!(o, " | {what}: {}", names.join(", "));
        }
    };
    part("in", s.input.iter().map(field).collect());
    part("out", s.output.iter().map(|f| f.name.clone()).collect());
    part("err", s.errors.iter().map(|(name, _)| name.clone()).collect());
    part("queries", s.queries.iter().map(|q| q.name.clone()).collect());
    o
}

/// A TOML file's tables as they are written: each with its header line and all that follows up
/// to the next header. What stands before the first header is a piece of its own.
fn tables(text: &str) -> Vec<&str> {
    let (mut out, mut from, mut at) = (Vec::new(), 0, 0);
    // The mark that ends the text of several lines this line begins in, if it does.
    let mut inside: Option<&str> = None;
    for l in text.split_inclusive('\n') {
        if inside.is_none() && l.starts_with('[') && at > from {
            out.push(&text[from..at]);
            from = at;
        }
        let mut rest = l;
        loop {
            match inside {
                Some(end) => match rest.find(end) {
                    Some(i) => (rest, inside) = (&rest[i + 3..], None),
                    None => break,
                },
                None => {
                    let marks = ["\"\"\"", "'''"];
                    // A comment opens nothing. (A `#` in a text on the same line as the
                    // opening of another is the one thing this misreads.)
                    let code = rest.split('#').next().unwrap_or("");
                    match marks.iter().filter_map(|m| Some((code.find(m)?, *m))).min() {
                        Some((i, m)) => (rest, inside) = (&rest[i + 3..], Some(m)),
                        None => break,
                    }
                }
            }
        }
        at += l.len();
    }
    out.push(&text[from..]);
    out
}

/// `spec.toml` with its first example only; the others by name and what they expect.
fn with_one_example(text: &str, s: &Spec) -> String {
    let mut o = String::new();
    let mut seen = 0;
    for table in tables(text) {
        if table.starts_with("[[example]]") {
            seen += 1;
        }
        let of_example = table.starts_with("[[example]]") || table.starts_with("[example.") || table.starts_with("[[example.");
        if !of_example || seen <= 1 {
            o.push_str(table);
        }
    }
    let mut o = o.trim_end().to_string();
    let rest = s.examples.get(1..).unwrap_or_default();
    if !rest.is_empty() {
        let names: Vec<String> = rest.iter().take(NAMED).map(|e| if let Some(err) = &e.err { format!("{} ({err})", e.name) } else { e.name.clone() }).collect();
        let _ = write!(o, "\n# {} more example{}: {}", rest.len(), if rest.len() == 1 { "" } else { "s" }, names.join("; "));
        if rest.len() > NAMED {
            o.push_str("; ...");
        }
    }
    o
}

/// `kumi.toml` without comments and long texts, its invariants and fixtures by name.
fn short_toml(text: &str) -> String {
    let mut o = String::new();
    let (mut rules, mut fixtures) = (Vec::new(), Vec::new());
    let key = |l: &str| {
        l.split_once('=')
            .map(|(k, _)| k.trim().to_string())
            .filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '"')))
    };
    for table in tables(text) {
        if table.starts_with("[[invariant]]") {
            rules.extend(
                table.lines().find_map(|l| Some(l.trim_start().strip_prefix("name")?.trim_start().strip_prefix('=')?.trim().trim_matches('"').to_string())),
            );
            continue;
        }
        let in_fixtures = table.starts_with("[fixtures]");
        // The mark that ends a text of several lines, inside one.
        let mut inside: Option<&str> = None;
        for l in table.lines() {
            if let Some(end) = inside {
                if l.contains(end) {
                    inside = None;
                }
                continue;
            }
            if l.trim().is_empty() || l.trim_start().starts_with('#') {
                continue;
            }
            inside = ["\"\"\"", "'''"].into_iter().find(|m| l.matches(m).count() == 1);
            match (in_fixtures, key(l)) {
                (true, None) => {}
                (true, Some(k)) => fixtures.push(k),
                (false, Some(k)) if inside.is_some() => {
                    let _ = writeln!(o, "{k} = \"\"\"...\"\"\"");
                }
                _ if l.chars().count() > LINE => {
                    let _ = writeln!(o, "{}...", l.chars().take(LINE).collect::<String>());
                }
                _ => {
                    let _ = writeln!(o, "{l}");
                }
            }
        }
    }
    for (what, names) in [("fixture", fixtures), ("invariant", rules)] {
        if !names.is_empty() {
            let _ = writeln!(o, "# {} {what}{}: {}", names.len(), if names.len() == 1 { "" } else { "s" }, names.join("; "));
        }
    }
    o.trim_end().to_string()
}

/// `text` as a file with its name above it.
fn file(name: &str, text: &str) -> String {
    format!("\n=== {name} ===\n{}\n", text.trim())
}

/// What a part of the overview can be shown as, from the least on. The first is never too much
/// to try; which one is shown is decided by what fits.
struct Part {
    ways: Vec<String>,
    now: usize,
}

impl Part {
    fn new(mut ways: Vec<String>) -> Part {
        // A longer text is never the lesser way.
        for i in (1..ways.len()).rev() {
            if ways[i].len() < ways[i - 1].len() {
                ways.remove(i - 1);
            }
        }
        Part { ways, now: 0 }
    }
    fn text(&self) -> &str {
        &self.ways[self.now]
    }
    fn whole(&self) -> bool {
        self.now + 1 == self.ways.len()
    }
}

struct Script<'a> {
    spec: &'a Spec,
    line: String,
    /// Its files with the first example only, and with all of them.
    files: [String; 2],
    /// None: on the list. Some: those files.
    shown: Option<usize>,
}

/// How the scripts that are not shown in full are listed.
#[derive(Clone, Copy, PartialEq)]
enum List {
    /// By shard: the names.
    Names,
    /// By shard: the names with their routes.
    Routes,
    /// One line each, with the contract.
    Lines,
}

struct Overview<'a> {
    toml: Part,
    schema: Part,
    seed: Part,
    layouts: Part,
    scripts: Vec<Script<'a>>,
    list: List,
}

impl Overview<'_> {
    fn text(&self) -> String {
        let mut o = [&self.toml, &self.schema, &self.seed, &self.layouts].iter().map(|p| p.text()).collect::<String>();
        let listed: Vec<&Script> = self.scripts.iter().filter(|s| s.shown.is_none()).collect();
        if !listed.is_empty() {
            let _ = match listed.len() == self.scripts.len() {
                true => writeln!(o, "\n=== scripts ({}) ===", listed.len()),
                false => writeln!(o, "\n=== scripts ({}; {} of them in full below) ===", self.scripts.len(), self.scripts.len() - listed.len()),
            };
        }
        if self.list == List::Lines {
            listed.iter().for_each(|s| o.push_str(&s.line));
        } else {
            for shard in listed.chunk_by(|a, b| a.spec.shard == b.spec.shard) {
                let name = |s: &&Script| {
                    let name = s.spec.id.split_once('/').map_or(s.spec.id.as_str(), |(_, n)| n);
                    if self.list == List::Routes { format!("{name} ({})", route(s.spec)) } else { name.to_string() }
                };
                let _ = writeln!(o, "  {}/: {}", shard[0].spec.shard, shard.iter().map(name).collect::<Vec<_>>().join(", "));
            }
        }
        for s in &self.scripts {
            if let Some(way) = s.shown {
                o.push_str(&s.files[way]);
            }
        }
        o.push_str(&self.rest());
        o
    }

    /// The last line: what is not here, and where it is.
    fn rest(&self) -> String {
        let mut find: Vec<String> = Vec::new();
        if self.scripts.iter().any(|s| s.shown.is_none()) {
            match self.list {
                List::Lines => find.push("a script's files are in scripts/<shard>/<name>/".to_string()),
                _ => find.push("`kumi show <shard>` lists a shard's scripts with their contracts; their files are in scripts/<shard>/<name>/".to_string()),
            }
        }
        if !self.schema.whole() {
            find.push("the tables with their types are in schema.sql".to_string());
        }
        if find.is_empty() && self.toml.whole() && self.scripts.iter().all(|s| s.shown == Some(1)) {
            return String::new();
        }
        // With every script above it is said what is not, so that nobody asks for everything to
        // find out. A list of scripts says so by itself, and the room is worth more as a script.
        if self.scripts.iter().all(|s| s.shown.is_some()) {
            let cut = |mark: &str| self.scripts.iter().any(|s| s.shown == Some(0) && s.files[0].contains(mark));
            let left = [
                (cut(" more example"), "the examples a `#` line names"),
                (cut(" bytes) ===\n"), "the views given by size"),
                (!self.seed.whole(), "the seed file"),
                (!self.layouts.whole(), "the layouts"),
            ];
            let left: Vec<&str> = left.into_iter().filter_map(|(is, what)| is.then_some(what)).collect();
            if !left.is_empty() {
                find.push(format!("every script is above; left out: {}", left.join(", ")));
            }
        }
        find.push("`kumi show all --full` prints everything".to_string());
        format!("\n(kept short enough for a tool that cuts long output: {})\n", find.join("; "))
    }

    /// Do `change`, unless the overview gets longer than `limit`.
    fn try_within(&mut self, limit: usize, change: impl Fn(&mut Self), back: impl Fn(&mut Self)) -> bool {
        change(self);
        let fits = self.text().len() <= limit;
        if !fits {
            back(self);
        }
        fits
    }

    /// Do `change`, unless the overview gets too long with it.
    fn try_to(&mut self, change: impl Fn(&mut Self), back: impl Fn(&mut Self)) -> bool {
        self.try_within(FITS, change, back)
    }
}

/// The script of `kind` to write another one like: the shortest that shows most of what such a
/// script has.
fn model(scripts: &[Script], kind: Kind) -> Option<usize> {
    let of_kind = scripts.iter().enumerate().filter(|(_, s)| s.spec.kind == kind);
    of_kind.min_by_key(|(_, s)| (s.spec.queries.is_empty(), kind == Kind::Action && s.spec.errors.is_empty(), s.files[0].len())).map(|(i, _)| i)
}

/// The overview of `app`, whose files are under `root`.
pub fn of(root: &Path, app: &App, full: bool) -> String {
    let read = |path: &Path| std::fs::read_to_string(root.join(path)).unwrap_or_default();
    let toml = read(Path::new("kumi.toml"));
    let toml = Part::new([short_toml(&toml), toml].iter().map(|t| file("kumi.toml", t).trim_start().to_string()).collect());

    let tables = summarize_schema(&app.schema);
    let names: Vec<&str> = tables.iter().filter_map(|t| t.strip_prefix("table ")?.split(' ').next()).collect();
    let size = app.schema.len();
    let schema = match app.schema.trim().is_empty() {
        true => Part::new(vec![String::new()]),
        false => Part::new(vec![
            file(&format!("schema.sql ({} tables, {size} bytes)", names.len()), &names.join(", ")),
            file(&format!("schema.sql (summary, {size} bytes)"), &tables.join("\n")),
            file("schema.sql", &app.schema),
        ]),
    };

    let named = |files: &[(String, String)]| -> Part {
        if files.is_empty() {
            return Part::new(vec![String::new()]);
        }
        let sizes: Vec<String> = files.iter().map(|(name, text)| format!("{name} ({} bytes)", text.len())).collect();
        Part::new(vec![format!("\n{}\n", sizes.join(", ")), files.iter().map(|(name, text)| file(name, text)).collect()])
    };
    let seed: Vec<(String, String)> = app.seed_file.iter().map(|f| (f.clone(), read(Path::new(f)))).filter(|(_, t)| !t.trim().is_empty()).collect();
    let mut layouts: Vec<(String, String)> = std::fs::read_dir(root.join("layouts"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| format!("layouts/{}", e.file_name().to_string_lossy()))
        .filter(|name| name.ends_with(".html"))
        .map(|name| (name.clone(), read(Path::new(&name))))
        .collect();
    layouts.sort();

    let scripts = app.specs.iter().map(|s| {
        let at = |name: &str| format!("scripts/{}/{name}", s.id);
        let (spec, body, view) = (read(Path::new(&at("spec.toml"))), read(Path::new(&at("body.rs"))), read(Path::new(&at("view.html"))));
        let mut files = [file(&at("spec.toml"), &with_one_example(&spec, s)), file(&at("spec.toml"), &spec)];
        for (way, f) in files.iter_mut().enumerate() {
            f.push_str(&file(&at("body.rs"), &body));
            match view.len() {
                0 => {}
                n if n > VIEW && way == 0 => {
                    let _ = writeln!(f, "\n=== {} ({n} bytes) ===", at("view.html"));
                }
                _ => f.push_str(&file(&at("view.html"), &view)),
            }
        }
        Script { spec: s, line: line(s) + "\n", files, shown: None }
    });
    let mut o = Overview { toml, schema, seed: named(&seed), layouts: named(&layouts), scripts: scripts.collect(), list: List::Names };

    if full {
        for p in [&mut o.toml, &mut o.schema, &mut o.seed, &mut o.layouts] {
            p.now = p.ways.len() - 1;
        }
        o.scripts.iter_mut().for_each(|s| s.shown = Some(1));
        return o.text();
    }

    // What there is comes first: every script's contract and every table's columns. An app too
    // large for that gets the names, and more only after something to copy from.
    let columns = 1.min(o.schema.ways.len() - 1);
    let all = o.try_to(|o| (o.list, o.schema.now) = (List::Lines, columns), |o| (o.list, o.schema.now) = (List::Names, 0));
    let mut order: Vec<usize> = [Kind::Action, Kind::Page, Kind::Job].into_iter().filter_map(|k| model(&o.scripts, k)).collect();
    for &i in &order {
        o.try_to(|o| o.scripts[i].shown = Some(0), |o| o.scripts[i].shown = None);
    }
    if !all {
        o.try_to(|o| o.schema.now = columns, |o| o.schema.now = 0);
        o.try_to(|o| o.list = List::Routes, |o| o.list = List::Names);
    }
    // Full schema, and seed and layouts when small, avoid extra file reads; extra non-model
    // scripts and extra examples expand only while the overview stays compact (EXTRA_FITS),
    // unless every script fits.
    let last = |p: &Part| p.ways.len() - 1;
    let was = o.schema.now;
    o.try_to(|o| o.schema.now = last(&o.schema), |o| o.schema.now = was);
    o.try_within(EXTRA_FITS, |o| o.toml.now = last(&o.toml), |o| o.toml.now = 0);
    let shown: Vec<Option<usize>> = o.scripts.iter().map(|s| s.shown).collect();
    o.try_to(|o| o.scripts.iter_mut().for_each(|s| s.shown = s.shown.or(Some(0))), |o| o.scripts.iter_mut().zip(&shown).for_each(|(s, was)| s.shown = *was));
    // The scripts go first: one of them is up to three files to open, the seed is one.
    let small = |p: &Part| if p.ways[last(p)].len() <= SMALL { FITS } else { EXTRA_FITS };
    o.try_within(small(&o.seed), |o| o.seed.now = last(&o.seed), |o| o.seed.now = 0);
    let mut others: Vec<usize> = (0..o.scripts.len()).filter(|i| !order.contains(i)).collect();
    others.sort_by_key(|&i| o.scripts[i].files[0].len());
    order.extend(others);
    for &i in order.iter().filter(|&&i| o.scripts[i].shown.is_none()).collect::<Vec<_>>() {
        if !o.try_within(EXTRA_FITS, |o| o.scripts[i].shown = Some(0), |o| o.scripts[i].shown = None) {
            break;
        }
    }
    o.try_within(small(&o.layouts), |o| o.layouts.now = last(&o.layouts), |o| o.layouts.now = 0);
    for &i in &order {
        if o.scripts[i].shown == Some(0) {
            o.try_within(EXTRA_FITS, |o| o.scripts[i].shown = Some(1), |o| o.scripts[i].shown = Some(0));
        }
    }
    o.text()
}

/// `schema.sql` with one line per table: its columns.
fn summarize_schema(schema: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut indexes = 0usize;
    let mut cur_table: Option<(String, Vec<String>, usize)> = None;
    for raw in schema.lines() {
        let line = raw.split("--").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if cur_table.is_none() {
            if upper.starts_with("CREATE ") && (upper.contains(" INDEX ") || upper.contains(" UNIQUE INDEX ")) {
                indexes += 1;
                continue;
            }
            if upper.starts_with("CREATE TABLE ") || upper.starts_with("CREATE VIRTUAL TABLE ") {
                let rest = if upper.starts_with("CREATE VIRTUAL TABLE ") { &line[21..] } else { &line[13..] };
                let rest = rest.trim();
                let rest = if rest.len() >= 13 && rest[..13].eq_ignore_ascii_case("IF NOT EXISTS") { rest[13..].trim() } else { rest };
                let name: String =
                    rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '"' | '`')).filter(|c| !matches!(c, '"' | '`')).collect();
                let opens = line.chars().filter(|&c| c == '(').count();
                let closes = line.chars().filter(|&c| c == ')').count();
                if opens > closes {
                    cur_table = Some((name, Vec::new(), opens - closes));
                } else if !name.is_empty() {
                    out.push(format!("table {name}"));
                }
            }
            continue;
        }
        if let Some((_name, cols, depth)) = cur_table.as_mut() {
            if *depth == 1 {
                let first = line.split_whitespace().next().unwrap_or("").trim_matches(|c| matches!(c, '"' | '`' | ','));
                let kw = first.to_ascii_uppercase();
                if !first.is_empty() && !first.starts_with(')') && !matches!(kw.as_str(), "PRIMARY" | "FOREIGN" | "UNIQUE" | "CHECK" | "CONSTRAINT" | "WITHOUT")
                {
                    cols.push(first.to_string());
                }
            }
            let opens = line.chars().filter(|&c| c == '(').count();
            let closes = line.chars().filter(|&c| c == ')').count();
            *depth = (*depth + opens).saturating_sub(closes);
            if *depth == 0 {
                let (name, cols, _) = cur_table.take().unwrap();
                out.push(format!("table {name} ({})", cols.join(", ")));
            }
        }
    }
    if let Some((name, cols, _)) = cur_table {
        out.push(format!("table {name} ({})", cols.join(", ")));
    }
    if indexes > 0 {
        out.push(format!("({indexes} indexes)"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toml_file_is_cut_at_its_headers_and_nowhere_inside_a_text() {
        let text = "a = 1\n# a \"\"\" in a comment opens nothing\n[one]\nb = \"\"\"\n[not a header]\n\"\"\"\n[[two]]\nc = \'\'\'x\n[[nor this]] \"\"\"\n\'\'\'\nd = \"\"\"on one line\"\"\"\n[three]\n";
        let t = tables(text);
        assert_eq!(t.concat(), text);
        assert_eq!(t.iter().map(|t| t.lines().next().unwrap()).collect::<Vec<_>>(), ["a = 1", "[one]", "[[two]]", "[three]"]);
        assert_eq!(tables(""), [""]);
    }

    #[test]
    fn a_short_kumi_toml_keeps_the_settings_and_names_the_rest() {
        let text = "# About.\nname = \"x\"   # kept as it is\n\n[site]\nlong = \"\"\"\nsecret = 1\n\"\"\"\nsql = \"";
        let text = format!(
            "{text}{}\"\n\n[fixtures]\nmany = \"\"\"\nINSERT INTO t VALUES\n  (1, 'a = b');\n\"\"\"\none = \"INSERT\"\n\n[[invariant]]\nname = \"no gap\"\nsql = \"SELECT 1\"\nis = 0\n",
            "y".repeat(200)
        );
        let short = short_toml(&text);
        let lines: Vec<&str> = short.lines().collect();
        assert_eq!(lines[..3], ["name = \"x\"   # kept as it is", "[site]", "long = \"\"\"...\"\"\""]);
        assert!(lines[3].starts_with("sql = \"yyy") && lines[3].ends_with("y...") && lines[3].len() == LINE + 3, "{short}");
        assert_eq!(lines[4..], ["# 2 fixtures: many; one", "# 1 invariant: no gap"]);
    }

    #[test]
    fn a_part_never_calls_a_longer_text_the_lesser_way() {
        let p = Part::new(vec!["four".into(), "abc".into(), "abcde".into()]);
        assert_eq!((p.text(), p.ways.len(), p.whole()), ("abc", 2, false));
        assert!(Part::new(vec![String::new()]).whole());
    }
}
