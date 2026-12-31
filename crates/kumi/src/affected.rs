//! `kumi test --affected [base]` and `kumi check --affected [base]`: which scripts the files
//! that changed can reach, and why.
//!
//! The changed files are git's answer (the working tree with everything untracked, against
//! the last commit or against where this branch left `base`). Each is followed through what
//! the app's files say about each other (`graph.rs`) to the scripts whose tests can now come
//! out differently. The one rule that decides every doubt here: **a script is left out only
//! when nothing it is made of changed.** What cannot be followed selects every script and says
//! so; too many tests cost seconds, one too few is a green result that is not true.
use crate::graph::{Links, Names, contains_ascii_ci, grouped, has_helper_test, schema_file, sql_has_any_word, sql_has_word, words};
use crate::land;
use crate::spec::{self, App, Database, Kind, Spec};
use kumi_rt::json;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

/// One thing that changed, and the scripts it reaches.
struct Cause {
    what: String,
    hits: Names,
}

pub struct Affected {
    /// `<shard>/<name>` of every selected script, and `helpers/<name>` of every selected
    /// `helpers/<name>_test.rs`.
    pub ids: Names,
    causes: Vec<Cause>,
    /// Changed files no test depends on.
    quiet: Vec<String>,
    /// What the working tree was compared with.
    since: String,
}

/// The command that asks.
#[derive(Clone, Copy, PartialEq)]
pub enum Asks {
    Check,
    Test,
    /// `kumi test --quick`: the interpreter runs the tests, the compiler checks beside it.
    Quick,
}

// ---------------------------------------------------------------------------------------
// From a thing to the scripts whose tests depend on it
// ---------------------------------------------------------------------------------------

pub fn everything(app: &App) -> Names {
    let tests = app.helper_tests.iter().map(|(stem, _, _)| format!("helpers/{}", stem.strip_suffix("_test").unwrap_or(stem)));
    app.specs.iter().map(|s| s.id.clone()).chain(tests).collect()
}

/// A page that an action shows again with its errors is part of that action: it is compiled
/// with it and rendered by its examples.
pub fn with_forms(app: &App, mut ids: Names) -> Names {
    let more: Vec<String> = app.specs.iter().filter(|s| s.form.as_ref().is_some_and(|p| ids.contains(p))).map(|s| s.id.clone()).collect();
    ids.extend(more);
    ids
}

/// A script and, when its contract changed (`spec.toml`), those that hold a copy of a part of it:
/// who queues the job, whose examples say what the page is pushed.
pub fn by_script(app: &App, s: &Spec, contract: bool) -> Names {
    let mut out = Names::from([s.id.clone()]);
    if contract {
        let queues = |x: &&Spec| s.kind == Kind::Job && x.jobs.contains(&s.id);
        // An entry without a page says that nothing at all is pushed.
        let pushes = |x: &&Spec| s.kind == Kind::Page && x.examples.iter().flat_map(|e| &e.pushes).any(|p| p.page == s.id || p.page.is_empty());
        out.extend(app.specs.iter().filter(|x| queues(x) || pushes(x)).map(|x| x.id.clone()));
    }
    out
}

/// Whoever uses one of these helpers, through any number of others; their unit tests too.
pub fn by_helpers(app: &App, links: &Links, names: &Names) -> Names {
    let reach = links.helpers_reaching(names);
    let scripts = links.scripts.iter().filter(|(_, u)| !u.helpers.is_disjoint(&reach)).map(|(id, _)| id.clone());
    let mut out: Names = scripts.collect();
    for (stem, uses) in &links.helper_tests {
        if (reach.contains(stem) && has_helper_test(app, stem)) || !uses.is_disjoint(&reach) {
            out.insert(format!("helpers/{stem}"));
        }
    }
    out
}

/// Whoever includes one of these partials (by file name), through others or through a layout.
pub fn by_partials(app: &App, links: &Links, files: &Names) -> Names {
    let reach = links.partials_reaching(files);
    if !links.error_page.is_disjoint(&reach) {
        return everything(app);
    }
    let layouts: Names = links.layouts.iter().filter(|(_, p)| !p.is_disjoint(&reach)).map(|(l, _)| l.clone()).collect();
    let mut out = by_layouts(app, &layouts);
    out.extend(links.scripts.iter().filter(|(_, u)| !u.partials.is_disjoint(&reach)).map(|(id, _)| id.clone()));
    out
}

pub fn by_layouts(app: &App, names: &Names) -> Names {
    app.specs.iter().filter(|s| s.layout.as_ref().is_some_and(|l| names.contains(l))).map(|s| s.id.clone()).collect()
}

/// Whoever uses one of these shared types: in its contract, its body, a helper it calls, or in
/// the input of a job it queues.
pub fn by_types(app: &App, links: &Links, names: &Names) -> Names {
    let reach = links.types_reaching(names);
    let helpers: Names = links.helpers.iter().filter(|(_, u)| !u.types.is_disjoint(&reach)).map(|(h, _)| h.clone()).collect();
    let mut out = if helpers.is_empty() { Names::new() } else { by_helpers(app, links, &helpers) };
    let typed: Vec<&Spec> = app.specs.iter().filter(|s| !links.scripts[&s.id].types.is_disjoint(&reach)).collect();
    for s in typed {
        out.extend(by_script(app, s, true));
    }
    out
}

/// The words of every statement a script's examples run: the rows they start from, and what
/// they look at afterwards.
pub fn example_words(app: &App, s: &Spec) -> Names {
    let mut out = Names::new();
    for e in &s.examples {
        for f in spec::expand_fixtures(&e.fixtures, &app.fixtures) {
            out.extend(app.fixtures.get(&f).map(|sql| words(sql)).unwrap_or_default());
        }
        let checks = e.db.iter().map(|(q, _)| q).chain(e.db_rows.iter().map(|(q, _)| q)).chain(e.db_opens.iter().map(|(q, _)| q));
        for sql in e.seed.iter().chain(checks) {
            out.extend(words(sql));
        }
    }
    out
}

/// The tables and views of a schema, lower-case.
pub fn table_names(schema: &str) -> Names {
    let of = |s: &land::Stmt| land::object_of(&s.norm).filter(|(o, _)| o.starts_with("table:") || o.starts_with("view:")).map(|(_, t)| t);
    land::statements(schema).0.iter().filter_map(of).collect()
}

fn writes(s: &Spec) -> Names {
    s.queries.iter().flat_map(|q| &q.writes).chain(&s.writes).map(|t| t.to_ascii_lowercase()).collect()
}

/// Whether an invariant over these tables is really put to the test by a script: it writes one
/// of them, or its examples put rows there. (`example` is `example_words` of the script.)
pub fn held_by(s: &Spec, example: &Names, tables: &Names) -> bool {
    !example.is_disjoint(tables) || !writes(s).is_disjoint(tables)
}

/// The foreign keys a schema writes down: `(table, column, table it points to)`, lower-case.
pub fn references(schema: &str) -> Vec<(String, Option<String>, String)> {
    references_from(&land::statements(schema).0)
}

fn references_from(stmts: &[land::Stmt]) -> Vec<(String, Option<String>, String)> {
    let mut out = Vec::new();
    for st in stmts {
        if !contains_ascii_ci(&st.norm, b"references") {
            continue;
        }
        let Some((object, table)) = land::object_of(&st.norm) else { continue };
        if !(object.starts_with("table:") || object.starts_with("alter:")) {
            continue;
        }
        let parts = pieces(&st.norm);
        // The word a column's definition starts with, and the list a `FOREIGN KEY (...)` names.
        let (mut depth, mut first, mut key): (i32, Option<String>, Option<String>) = (0, None, None);
        for (i, w) in parts.iter().enumerate() {
            match w.as_str() {
                "(" => {
                    depth += 1;
                    if depth == 1 {
                        first = parts.get(i + 1).cloned();
                    }
                }
                ")" => depth -= 1,
                "," if depth == 1 => (first, key) = (parts.get(i + 1).cloned(), None),
                "key" if i > 0 && parts[i - 1] == "foreign" => {
                    let list: Vec<&str> = parts[i + 1..].iter().skip(1).take_while(|p| *p != ")").filter(|p| *p != ",").map(String::as_str).collect();
                    key = Some(list.join(", "));
                }
                "references" => {
                    // `schema.table`: the table is the last of them.
                    let mut at = i + 1;
                    while parts.get(at + 1).is_some_and(|p| p == ".") {
                        at += 2;
                    }
                    if let Some(parent) = parts.get(at) {
                        let inline = first.clone().filter(|_| depth == 1 && object.starts_with("table:"));
                        out.push((table.clone(), key.clone().or(inline), parent.clone()));
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// A statement's names, keywords and punctuation in order, lower-case, without its texts and
/// comments.
pub fn pieces(sql: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = sql.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' => while chars.next().is_some_and(|(_, x)| x != '\'') {},
            '-' if sql[at..].starts_with("--") => while chars.next().is_some_and(|(_, x)| x != '\n') {},
            '/' if sql[at..].starts_with("/*") => {
                let end = sql[at + 2..].find("*/").map_or(sql.len(), |e| at + e + 4);
                while chars.next_if(|(i, _)| *i < end).is_some() {}
            }
            '"' | '`' | '[' => {
                let end = if c == '[' { ']' } else { c };
                let mut name = String::new();
                for (_, x) in chars.by_ref() {
                    if x == end {
                        break;
                    }
                    name.push(x);
                }
                out.push(name.to_ascii_lowercase());
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut end = at + c.len_utf8();
                while let Some((i, x)) = chars.next_if(|(_, x)| x.is_alphanumeric() || *x == '_') {
                    end = i + x.len_utf8();
                }
                out.push(sql[at..end].to_ascii_lowercase());
            }
            c if c.is_whitespace() => {}
            c => out.push(c.to_string()),
        }
    }
    out
}

/// Expand a set of table/view names backwards to include underlying tables of any views
/// and source tables of any triggers that write to them.
fn expand_sources(schema: &str, tables: &Names, mut targets: Names) -> Names {
    let mut derived = Vec::new();
    for st in land::statements(schema).0 {
        let Some((object, of)) = land::object_of(&st.norm) else { continue };
        match object.split_once(':') {
            Some(("view", _)) => derived.push((false, of, words(&st.norm))),
            Some(("trigger", _)) => derived.push((true, of, words(&st.norm))),
            _ => {}
        }
    }
    loop {
        let before = targets.len();
        for (trigger, of, w) in &derived {
            if !*trigger && targets.contains(of) {
                targets.extend(w.intersection(tables).cloned());
            }
            if *trigger && !w.is_disjoint(&targets) {
                targets.insert(of.clone());
            }
        }
        if targets.len() == before {
            break;
        }
    }
    targets
}

fn example_hits_any(app: &App, s: &Spec, fixture_hits: &HashMap<&str, bool>, targets: &Names) -> bool {
    if targets.is_empty() {
        return false;
    }
    for e in &s.examples {
        if !e.fixtures.is_empty() {
            for f in spec::expand_fixtures(&e.fixtures, &app.fixtures) {
                if fixture_hits.get(f.as_str()).copied().unwrap_or(false) {
                    return true;
                }
            }
        }
        let checks = e.db.iter().map(|(q, _)| q).chain(e.db_rows.iter().map(|(q, _)| q)).chain(e.db_opens.iter().map(|(q, _)| q));
        for sql in e.seed.iter().chain(checks) {
            if sql_has_any_word(sql, targets) {
                return true;
            }
        }
    }
    false
}

/// Every script whose tests can come out differently when these tables change, in their
/// definition or in the rows every test starts from. `schemas`: the schema as it is, and as it was.
pub fn by_tables(app: &App, names: &Names, schemas: &[&str]) -> Names {
    let mut names: Names = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let mut views = Names::new();
    let mut tables = Names::new();
    let mut derived = Vec::new();
    let mut keys = Vec::new();
    for schema in schemas {
        let stmts = land::statements(schema).0;
        for st in &stmts {
            let Some((object, of)) = land::object_of(&st.norm) else { continue };
            match object.split_once(':') {
                Some(("table", t)) => {
                    tables.insert(t.to_string());
                }
                Some((kind @ ("view" | "trigger"), _)) => {
                    if kind == "view" {
                        tables.insert(of.clone());
                        views.insert(of.clone());
                    }
                    derived.push((kind == "trigger", of, words(&st.norm)));
                }
                _ => {}
            }
        }
        keys.extend(references_from(&stmts));
    }
    // A view over a changed table has changed; a trigger carries a change both ways between
    // the table it is on and those it writes.
    loop {
        let before = names.len();
        for (trigger, of, w) in &derived {
            if !w.is_disjoint(&names) {
                names.insert(of.clone());
            }
            if *trigger && names.contains(of) {
                names.extend(w.intersection(&tables).cloned());
            }
        }
        if names.len() == before {
            break;
        }
    }
    let changed_views: Names = views.intersection(&names).cloned().collect();
    // Rows of a table that points to a changed one are checked against it; taking a row out of
    // a table that a changed one points to reaches its rows, through any number of tables.
    let children: Names = keys.iter().filter(|(_, _, parent)| names.contains(parent)).map(|(t, _, _)| t.clone()).collect();
    let mut above = names.clone();
    loop {
        let more: Names = keys.iter().filter(|(t, _, parent)| above.contains(t) && !above.contains(parent)).map(|(_, _, p)| p.clone()).collect();
        if more.is_empty() {
            break;
        }
        above.extend(more);
    }
    let on_update = schemas.iter().any(|s| contains_ascii_ci(s, b"on update"));
    // An invariant that looks at a changed table, with everything it looks at.
    let invariants: Vec<Names> = app
        .invariants
        .iter()
        .filter(|i| sql_has_any_word(&i.sql, &names))
        .map(|i| words(&i.sql).intersection(&tables).cloned().collect::<Names>())
        .filter(|t| !t.is_disjoint(&names))
        .collect();
    let mut inv_union = names.clone();
    for t in &invariants {
        inv_union.extend(t.iter().cloned());
    }
    let contains_ci = |set: &Names, name: &str| -> bool {
        if name.bytes().all(|b| !b.is_ascii_uppercase()) { set.contains(name) } else { set.contains(&name.to_ascii_lowercase()) }
    };
    let fixture_hits: HashMap<&str, bool> = app.fixtures.iter().map(|(k, sql)| (k.as_str(), sql_has_any_word(sql, &inv_union))).collect();
    let mut out = Names::new();
    for s in &app.specs {
        let writes_any = |targets: &Names| s.queries.iter().flat_map(|q| &q.writes).chain(&s.writes).any(|t| contains_ci(targets, t));
        let mut reads = s.queries.iter().flat_map(|q| &q.reads).chain(&s.reads).chain(s.watch.iter().map(|w| &w.table)).chain(&s.flags);
        if writes_any(&names)
            || writes_any(&children)
            || reads.any(|t| contains_ci(&names, t))
            || (!changed_views.is_empty() && s.queries.iter().any(|q| sql_has_any_word(&q.sql, &changed_views)))
            || s.queries
                .iter()
                .filter(|q| q.writes.iter().any(|t| contains_ci(&above, t)))
                .any(|q| on_update || sql_has_word(&q.sql, "delete") || sql_has_word(&q.sql, "replace"))
            || invariants.iter().any(writes_any)
            || s.invariants.iter().any(|i| sql_has_any_word(&i.sql, &names))
            || example_hits_any(app, s, &fixture_hits, &inv_union)
        {
            out.insert(s.id.clone());
        }
    }
    out
}

/// Every test starts from the seed's rows and holds the app's invariants to them. When a change
/// can break one there without any script of its own, one script is enough to see it.
fn or_any(app: &App, names: &Names, hits: Names) -> Names {
    let looked_at = app.seed.as_deref().is_some_and(|s| sql_has_any_word(s, names)) || app.invariants.iter().any(|i| sql_has_any_word(&i.sql, names));
    match app.specs.first() {
        Some(s) if hits.is_empty() && app.seed.is_some() && looked_at => Names::from([s.id.clone()]),
        _ => hits,
    }
}

// ---------------------------------------------------------------------------------------
// From the files that changed to those things
// ---------------------------------------------------------------------------------------

/// The statements that one of two SQL files has and the other has not, without comments and
/// spacing. `None` when both hold the same ones in another order.
fn changed_statements(old: &str, new: &str) -> Option<Vec<String>> {
    let norms = |sql: &str| -> Vec<String> { land::statements(sql).0.into_iter().map(|s| s.norm).collect() };
    let (old, new) = (norms(old), norms(new));
    if old == new {
        return Some(Vec::new());
    }
    // Cancel the earliest matching occurrences on both sides, preserving the original
    // order of additions and then removals (including duplicate statements).
    let mut counts = HashMap::<&str, usize>::new();
    for stmt in &old {
        *counts.entry(stmt).or_default() += 1;
    }
    let mut out = Vec::new();
    for stmt in new {
        match counts.get_mut(stmt.as_str()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(stmt),
        }
    }
    let mut gone = Vec::new();
    for stmt in old.iter().rev() {
        let n = counts.get_mut(stmt.as_str()).unwrap();
        if *n > 0 {
            gone.push(stmt.clone());
            *n -= 1;
        }
    }
    out.extend(gone.into_iter().rev());
    (!out.is_empty()).then_some(out)
}

/// The table a statement of a seed file changes.
fn seeded(statement: &str) -> Option<String> {
    let parts = pieces(statement);
    let at = match parts.first()?.as_str() {
        "insert" | "replace" => parts.iter().position(|p| p == "into")?,
        "delete" => parts.iter().position(|p| p == "from")?,
        "update" if parts.get(1).is_some_and(|p| p == "or") => 2,
        "update" => 0,
        _ => return None,
    };
    let mut at = at + 1;
    while parts.get(at + 1).is_some_and(|p| p == ".") {
        at += 2;
    }
    parts.get(at).cloned()
}

/// One git process for the whole comparison, started only if we need old contents.
/// Read each answer before sending the next request so neither pipe can fill up.
struct Blobs {
    git: Child,
    out: Option<BufReader<ChildStdout>>,
}

impl Blobs {
    fn open(root: &Path) -> Option<Self> {
        let mut git = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["cat-file", "--batch"])
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let out = BufReader::new(git.stdout.take()?);
        Some(Self { git, out: Some(out) })
    }

    fn read(&mut self, object: &str) -> Option<Option<String>> {
        writeln!(self.git.stdin.as_mut()?, "{object}").ok()?;
        let mut header = String::new();
        let out = self.out.as_mut()?;
        out.read_line(&mut header).ok()?;
        if header.strip_suffix(" missing\n") == Some(object) {
            return Some(None);
        }
        let (_, size) = header.trim_end().split_once(" blob ")?;
        let mut data = vec![0; size.parse::<usize>().ok()?];
        out.read_exact(&mut data).ok()?;
        let mut end = [0];
        out.read_exact(&mut end).ok()?;
        (end[0] == b'\n').then(|| Some(String::from_utf8_lossy(&data).trim_end_matches('\n').to_string()))
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        self.git.stdin.take();
        // A malformed response can leave the writer blocked on an unread payload.
        self.out.take();
        let _ = self.git.wait();
    }
}

struct Change<'a> {
    app: &'a App,
    links: Links,
    /// The commit compared with.
    base: String,
    blobs: Option<Blobs>,
    causes: Vec<Cause>,
    quiet: Vec<String>,
    compared_schema: bool,
    compared_seed: bool,
}

impl Change<'_> {
    fn cause(&mut self, what: impl Into<String>, hits: Names) {
        let (what, hits) = (what.into(), with_forms(self.app, hits));
        match self.causes.iter_mut().find(|c| c.what == what) {
            Some(c) => c.hits.extend(hits),
            None => self.causes.push(Cause { what, hits }),
        }
    }

    fn all(&mut self, what: impl Into<String>) {
        self.cause(what, everything(self.app));
    }

    /// The file as it was, when it was there.
    fn was(&mut self, path: &str) -> Option<String> {
        let object = format!("{}:./{path}", self.base);
        if !object.contains(['\n', '\r']) {
            if self.blobs.is_none() {
                self.blobs = Blobs::open(&self.app.root);
            }
            if let Some(answer) = self.blobs.as_mut().and_then(|b| b.read(&object)) {
                return answer;
            }
            self.blobs = None;
        }
        // Unusual paths that cannot be sent on one line, or a failed batch.
        land::git_opt(&self.app.root, &["show", &object])
    }

    /// Reconstruct the old schema in the same order as spec::read_schema. Use
    /// the base tree, since a fragment can be renamed, deleted or entirely new.
    fn old_schema(&mut self) -> Option<String> {
        let base = schema_file(self.app);
        let mut sql = spec::strip_pg_dump_meta(&self.was(base)?);
        let files = land::git_opt(&self.app.root, &["ls-tree", "-r", "-z", &self.base, "--", "schema/"])?;
        for entry in files.split_terminator('\0') {
            let (mode, path) = entry.split_once('\t')?;
            if mode.starts_with("100") && path != base && path.strip_prefix("schema/").is_some_and(spec::schema_part) {
                sql.push_str("\n;\n");
                sql.push_str(&spec::strip_pg_dump_meta(&self.was(path)?));
            }
        }
        Some(sql)
    }

    fn schema(&mut self, path: &str) {
        if self.compared_schema {
            return;
        }
        self.compared_schema = true;
        let Some(old) = self.old_schema() else { return self.all(format!("{path} (previous schema unknown)")) };
        let app = self.app;
        // Triggers run in the order they were made, and statements may build on earlier ones.
        let Some(changed) = changed_statements(&old, &app.schema) else {
            return self.all(format!("{path} (its statements run in another order)"));
        };
        if changed.is_empty() {
            return self.quiet.push(format!("{path} (comments and spacing)"));
        }
        let mut names = Names::new();
        for s in &changed {
            match land::object_of(s) {
                Some((_, table)) => names.insert(table),
                None => return self.all(format!("{path} (`{}`)", crate::seed::begins(s).chars().take(60).collect::<String>())),
            };
        }
        if !self.same_ids(&old, app.seed.as_deref()) {
            return self.all(format!("{path} (the ids the seed gives, which property tests draw from, changed)"));
        }
        for t in &names {
            let one = Names::from([t.clone()]);
            let hits = or_any(app, &one, by_tables(app, &one, &[&app.schema, &old]));
            self.cause(format!("table:{t}"), hits);
        }
    }

    /// Whether the seed gave the same ids before. (PostgreSQL: not asked of the server; there
    /// a schema change is judged by its tables, and any change of the seed selects everything.)
    fn same_ids(&self, schema: &str, seed: Option<&str>) -> bool {
        self.app.database == Database::Postgres || crate::seed::ids(schema, seed.unwrap_or("")) == Some(self.app.seed_ids.clone())
    }

    /// Reconstruct the old seed in the same order as spec::load (`seed` in base kumi.toml,
    /// followed by `seed/*.sql` fragments in sorted order).
    fn old_seed(&mut self) -> Option<String> {
        let base_seed =
            self.was("kumi.toml").and_then(|t| t.parse::<toml::Table>().ok()).and_then(|t| t.get("seed").and_then(|v| v.as_str()).map(str::to_string));
        let mut parts: Vec<String> = Vec::new();
        if let Some(f) = &base_seed {
            parts.push(self.was(f)?);
        }
        let files = land::git_opt(&self.app.root, &["ls-tree", "-r", "-z", &self.base, "--", "seed/"])?;
        for entry in files.split_terminator('\0') {
            let (mode, path) = entry.split_once('\t')?;
            if mode.starts_with("100") && base_seed.as_deref() != Some(path) && path.strip_prefix("seed/").is_some_and(spec::seed_part) {
                parts.push(self.was(path)?);
            }
        }
        (!parts.is_empty()).then(|| parts.join("\n;\n"))
    }

    fn seed(&mut self, path: &str) {
        if self.compared_seed {
            return;
        }
        self.compared_seed = true;
        let app = self.app;
        let old = self.old_seed();
        let new = app.seed.as_deref();
        if old.is_none() && new.is_none() {
            return self.quiet.push(path.to_string());
        }
        let old_str = old.as_deref().unwrap_or("");
        let new_str = new.unwrap_or("");
        let Some(changed) = changed_statements(old_str, new_str) else { return self.all(format!("{path} (its statements run in another order)")) };
        if changed.is_empty() {
            return self.quiet.push(format!("{path} (comments and spacing)"));
        }
        let tables: Option<Names> = changed.iter().map(|s| seeded(s)).collect();
        // The schema as it was: when it changed too, its tables have their own cause.
        let Some(schema) = self.old_schema() else { return self.all(path) };
        let same = app.database != Database::Postgres && self.same_ids(&schema, Some(old_str));
        let Some(tables) = tables.filter(|_| same) else { return self.all(format!("{path} (rows every test starts from)")) };
        for t in &tables {
            let one = Names::from([t.clone()]);
            let hits = or_any(app, &one, by_tables(app, &one, &[&app.schema]));
            self.cause(format!("{path} rows of table:{t}"), hits);
        }
    }

    fn invariant_hits(&self, sql: &str, still_present: bool) -> Names {
        let app = self.app;
        let tables = table_names(&app.schema);
        let sql_words = words(sql);
        if sql_words.iter().any(|w| w.starts_with("kumi_")) {
            return everything(app);
        }
        let looks_at: Names = sql_words.intersection(&tables).cloned().collect();
        if looks_at.is_empty() {
            return if still_present { app.specs.first().map(|s| Names::from([s.id.clone()])).unwrap_or_default() } else { Names::new() };
        }
        let looks_at = expand_sources(&app.schema, &tables, looks_at);
        let fixture_hits = app.fixtures.iter().map(|(k, sql)| (k.as_str(), sql_has_any_word(sql, &looks_at))).collect();
        let held: Names = app
            .specs
            .iter()
            .filter(|s| !writes(s).is_disjoint(&looks_at) || example_hits_any(app, s, &fixture_hits, &looks_at))
            .map(|s| s.id.clone())
            .collect();
        let hits = or_any(app, &looks_at, held);
        if hits.is_empty() && still_present { app.specs.first().map(|s| Names::from([s.id.clone()])).unwrap_or_default() } else { hits }
    }

    fn invariants_file(&mut self, path: &str) {
        let parse = |text: &str| -> Option<Vec<(String, String, i64)>> {
            let t = text.parse::<toml::Table>().ok()?;
            let mut d = crate::diag::Diags::default();
            let list = spec::parse_invariant_toml(&t, path, &mut d);
            d.ok().then(|| list.into_iter().map(|i| (i.name, i.sql, i.is)).collect())
        };
        let old = match self.was(path) {
            None => Vec::new(),
            Some(text) => match parse(&text) {
                Some(v) => v,
                None => return self.all(path),
            },
        };
        let new = match std::fs::read_to_string(self.app.root.join(path)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return self.all(path),
            Ok(text) => match parse(&text) {
                Some(v) => v,
                None => return self.all(path),
            },
        };
        let mut any = false;
        for (name, sql, is) in old.iter().filter(|x| !new.contains(x)) {
            let _ = is;
            let hits = self.invariant_hits(sql, false);
            self.cause(format!("invariant \"{name}\""), hits);
            any = true;
        }
        for (name, sql, is) in new.iter().filter(|x| !old.contains(x)) {
            let _ = is;
            let hits = self.invariant_hits(sql, true);
            self.cause(format!("invariant \"{name}\""), hits);
            any = true;
        }
        if !any {
            self.quiet.push(format!("{path} (comments and spacing)"));
        }
    }

    fn config(&mut self) {
        let app = self.app;
        let Some(old) = self.was("kumi.toml").and_then(|t| t.parse::<toml::Table>().ok()) else { return self.all("kumi.toml (new)") };
        let new = &app.written;
        let mut keys: Names = old.keys().chain(new.keys()).cloned().collect();
        keys.retain(|k| old.get(k) != new.get(k));
        let quiet = self.quiet.len();
        for key in keys {
            match key.as_str() {
                // What `kumi mobile`, `kumi desktop` and `kumi deploy` read.
                "mobile" | "desktop" | "cloud" => self.quiet.push(format!("kumi.toml [{key}]")),
                "fixtures" => {
                    let of = |t: &toml::Table| t.get("fixtures").and_then(|f| f.as_table()).cloned().unwrap_or_default();
                    let (old, new) = (of(&old), of(new));
                    for name in old.keys().chain(new.keys()).filter(|n| old.get(*n) != new.get(*n)).collect::<std::collections::BTreeSet<_>>() {
                        self.fixture(name);
                    }
                }
                "invariant" => {
                    let of = |t: &toml::Table| t.get("invariant").and_then(|f| f.as_array()).cloned().unwrap_or_default();
                    let (old, new) = (of(&old), of(new));
                    for (i, still_present) in
                        old.iter().filter(|i| !new.contains(i)).map(|i| (i, false)).chain(new.iter().filter(|i| !old.contains(i)).map(|i| (i, true)))
                    {
                        let text = |k: &str| i.get(k).and_then(|v| v.as_str()).unwrap_or("");
                        let hits = self.invariant_hits(text("sql"), still_present);
                        self.cause(format!("invariant \"{}\"", text("name")), hits);
                    }
                }
                _ => self.all(format!("kumi.toml `{key}`")),
            }
        }
        if self.quiet.len() == quiet
            && !self.causes.iter().any(|c| c.what.starts_with("kumi.toml") || c.what.starts_with("fixture:") || c.what.starts_with("invariant"))
        {
            self.quiet.push("kumi.toml (comments and spacing)".into());
        }
    }

    fn fixture(&mut self, name: &str) {
        let app = self.app;
        let uses = |s: &&Spec| s.examples.iter().any(|e| spec::expand_fixtures(&e.fixtures, &app.fixtures).iter().any(|f| f == name));
        self.cause(format!("fixture:{name}"), app.specs.iter().filter(uses).map(|s| s.id.clone()).collect());
    }

    fn shared_types(&mut self) {
        let app = self.app;
        let Some(old) = self.was("types.toml").and_then(|t| t.parse::<toml::Table>().ok()) else { return self.all("types.toml (new)") };
        let new = std::fs::read_to_string(app.root.join("types.toml")).ok().and_then(|t| t.parse::<toml::Table>().ok()).unwrap_or_default();
        let changed: Names = old.keys().chain(new.keys()).filter(|k| old.get(*k) != new.get(*k)).cloned().collect();
        if changed.is_empty() {
            return self.quiet.push("types.toml (comments and spacing)".into());
        }
        // A name that is no type of its own here (`[types.Line]` keeps them one level down).
        let known: Names = app.shared_types.iter().map(|t| t.name.clone()).collect();
        if !changed.is_subset(&known) {
            return self.all("types.toml");
        }
        for t in &changed {
            self.cause(format!("type:{t}"), by_types(app, &self.links, &Names::from([t.clone()])));
        }
    }

    /// Pages whose HTML names a file under `static/`: they carry its version.
    fn asset(&mut self, path: &str) {
        let app = self.app;
        let url = format!("/{path}");
        let names = |html: &String| html.contains(&url);
        let partials: Names = app.partials.iter().filter(|(_, html)| names(html)).map(|(f, _)| f.clone()).collect();
        let layouts: Names = app.layouts.iter().filter(|(_, html)| names(html)).map(|(l, _)| l.clone()).collect();
        let mut hits = by_layouts(app, &layouts);
        hits.extend(by_partials(app, &self.links, &partials));
        hits.extend(app.specs.iter().filter(|s| s.view.iter().chain(&s.head).any(names)).map(|s| s.id.clone()));
        if app.error_page.as_ref().is_some_and(names) {
            hits = everything(app);
        }
        // A style sheet carries the versions of what it names, and every page that of the sheet.
        let sheets = app.statics.iter().filter(|(u, _, kind)| *kind == "text/css" && *u != url);
        if !path.ends_with(".css") && sheets.map(|(_, file, _)| file).any(|f| std::fs::read_to_string(f).is_ok_and(|css| css.contains(&url))) {
            hits.extend(app.specs.iter().filter(|s| s.kind == Kind::Page).map(|s| s.id.clone()));
        }
        self.found(path, path, hits);
    }

    /// A cause when it reaches something, a file without effect otherwise.
    fn found(&mut self, what: &str, path: &str, hits: Names) {
        if hits.is_empty() { self.quiet.push(path.to_string()) } else { self.cause(what, hits) }
    }

    fn file(&mut self, path: &str) {
        let app = self.app;
        let (folder, rest) = path.split_once('/').unwrap_or(("", path));
        let stem = rest.rsplit_once('.').map_or(rest, |(s, _)| s);
        if path == "kumi.toml" {
            return self.config();
        }
        if path == schema_file(app) || (folder == "schema" && spec::schema_part(rest)) {
            return self.schema(path);
        }
        if app.seed_file.as_deref() == Some(path) || (folder == "seed" && spec::seed_part(rest)) {
            return self.seed(path);
        }
        if folder == "invariants" && spec::invariant_part(rest) {
            return self.invariants_file(path);
        }
        match folder {
            "scripts" if rest.split_once('/').is_some_and(|(_, f)| f == "queries.toml") => self.shared_queries(path),
            "scripts" => {
                let mut parts = rest.splitn(3, '/');
                let id = [parts.next().unwrap_or(""), parts.next().unwrap_or("")].join("/");
                let inside = parts.next().unwrap_or("");
                match app.specs.iter().find(|s| s.id == id) {
                    Some(s) => self.cause(format!("scripts/{id}"), by_script(app, s, inside == "spec.toml")),
                    // One that is gone has no tests, and whoever still names it does not pass the checks.
                    None => self.quiet.push(path.to_string()),
                }
            }
            "helpers" if rest.ends_with("_test.rs") => {
                let short = stem.strip_suffix("_test").unwrap_or(stem);
                let hits = if has_helper_test(app, short) { Names::from([format!("helpers/{short}")]) } else { Names::new() };
                self.found(path, path, hits);
            }
            "helpers" if rest.ends_with(".rs") => {
                let hits = by_helpers(app, &self.links, &Names::from([stem.to_string()]));
                self.cause(format!("helper:{stem}"), hits);
            }
            "partials" => self.cause(format!("partial:{stem}"), by_partials(app, &self.links, &Names::from([rest.to_string()]))),
            "layouts" if stem == "error" => self.all("layout:error (every script can answer with it)"),
            "layouts" => self.cause(format!("layout:{stem}"), by_layouts(app, &Names::from([stem.to_string()]))),
            "fixtures" if rest.ends_with(".sql") && !rest.contains('/') => self.fixture(stem),
            "queries" => self.shared_queries(path),
            "" if path == "queries.toml" => self.shared_queries(path),
            "" if path == "types.toml" => self.shared_types(),
            "" if path.starts_with("rust-toolchain") || path == "Cargo.toml" || path == "Cargo.lock" => self.all(path),
            ".cargo" => self.all(path),
            "static" => self.asset(path),
            // What `kumi check` reads and no test does: it has just been checked.
            "migrations" | "components" => self.quiet.push(path.to_string()),
            _ => {
                let mut hits = Names::new();
                // A file an example uploads.
                for s in &app.specs {
                    let text = std::fs::read_to_string(s.dir.join("spec.toml")).unwrap_or_default();
                    if text.contains(rest) && crate::plan::example_files(&text).iter().any(|f| f.trim_start_matches("./") == path) {
                        hits.insert(s.id.clone());
                    }
                }
                // What a page's browser code is bundled from: it may import a file from anywhere.
                let bundled = ["ts", "tsx", "js", "jsx", "mjs", "css", "json", "lock"];
                if matches!(folder, "shared" | "lib") || path.rsplit_once('.').is_some_and(|(_, e)| bundled.contains(&e)) {
                    hits.extend(app.specs.iter().filter(|s| s.island.is_some()).map(|s| s.id.clone()));
                }
                // A helper that reads a file next to it while it is compiled.
                let name = path.rsplit('/').next().unwrap_or(path);
                let named: Names = app.helpers.iter().filter(|(_, src)| src.contains(name)).map(|(h, _)| h.clone()).collect();
                if !named.is_empty() && name.contains('.') {
                    hits.extend(by_helpers(app, &self.links, &named));
                }
                self.found(path, path, hits);
            }
        }
    }

    fn shared_queries(&mut self, path: &str) {
        let is_shard = path.starts_with("scripts/");
        let queries_of = |text: &str| -> Option<toml::Table> {
            let t = text.parse::<toml::Table>().ok()?;
            if is_shard {
                if t.keys().any(|k| k != "query") {
                    return None;
                }
                match t.get("query") {
                    None => Some(toml::Table::new()),
                    Some(toml::Value::Table(q)) => Some(q.clone()),
                    Some(_) => None,
                }
            } else {
                Some(t)
            }
        };
        let old = self.was(path).and_then(|t| queries_of(&t));
        let new = std::fs::read_to_string(self.app.root.join(path)).ok().and_then(|t| queries_of(&t));
        if let (Some(old), Some(new)) = (old, new) {
            let changed: Names = old.keys().chain(new.keys()).filter(|k| old.get(*k) != new.get(*k)).cloned().collect();
            if changed.is_empty() {
                return self.quiet.push(format!("{path} (comments and spacing)"));
            }
            let uses = |s: &&Spec| s.queries.iter().any(|q| q.shared_source.as_ref().is_some_and(|(file, name)| file == path && changed.contains(name)));
            let hits = self.app.specs.iter().filter(uses).map(|s| s.id.clone()).collect();
            return self.found(path, path, hits);
        }
        let uses = |s: &&Spec| s.queries.iter().any(|q| q.shared_source.as_ref().is_some_and(|(file, _)| file == path));
        let hits = self.app.specs.iter().filter(uses).map(|s| s.id.clone()).collect();
        self.found(path, path, hits);
    }
}

/// The files of the app that are not as they were at `base`, relative to its folder.
fn changed_files(app: &App, base: &str) -> Result<Names, String> {
    let root: &Path = &app.root;
    let list =
        |args: &[&str]| -> Result<Vec<String>, String> { Ok(land::git(root, args)?.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect()) };
    let mut out: Names =
        list(&["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff", "--ignore-submodules=none", "--relative", base, "--", "."])?.into_iter().collect();
    out.extend(list(&["ls-files", "--others", "--exclude-standard", "-z"])?);
    // What git was told not to look at can be part of the app all the same: files it ignores,
    // and files whose changes it does not report (`git update-index --assume-unchanged`).
    let schema = schema_file(app).to_string();
    let mut read = vec![
        "schema",
        "invariants",
        "seed",
        "scripts",
        "helpers",
        "layouts",
        "partials",
        "queries",
        "fixtures",
        "static",
        "kumi.toml",
        "types.toml",
        "queries.toml",
        &schema,
    ];
    read.extend(app.seed_file.as_deref());
    out.extend(list(&[&["ls-files", "--others", "--ignored", "--exclude-standard", "-z", "--"], read.as_slice()].concat())?);
    for line in list(&["ls-files", "-v", "-z"])? {
        let Some((tag, path)) = line.split_once(' ') else { continue };
        if (tag == "S" || tag.chars().all(|c| c.is_ascii_lowercase())) && root.join(path).exists() {
            out.insert(path.to_string());
        }
    }
    out.retain(|p| !p.starts_with(".kumi/"));
    Ok(out)
}

/// The scripts the change since `base` reaches. Without a base: since the last commit. `Err`
/// is a base that cannot be read, with how to write one.
pub fn of(app: &App, base: Option<&str>, asks: Asks) -> Result<Affected, String> {
    let all = |why: &str, since: &str| Affected {
        ids: everything(app),
        causes: vec![Cause { what: why.to_string(), hits: everything(app) }],
        quiet: Vec::new(),
        since: since.to_string(),
    };
    let commit = |r: &str| land::git_opt(&app.root, &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{r}^{{commit}}")]);
    if land::git_opt(&app.root, &["rev-parse", "--is-inside-work-tree"]).as_deref() != Some("true") {
        return Ok(all("this folder is not in a git work tree, so what changed is not known", "nothing"));
    }
    let head = commit("HEAD");
    let (from, since) = match base {
        None => match head {
            Some(h) => (h, "the last commit".to_string()),
            None => return Ok(all("there is no commit yet to compare with", "nothing")),
        },
        Some(b) => {
            let Some(at) = commit(b) else {
                let known = app.specs.iter().any(|s| s.shard == b || s.id == b);
                let fix = match known {
                    true => format!(
                        "`{b}` is a part of the app: `kumi test {b}` runs its tests. --affected takes a branch, a tag or a commit, or nothing (what is not committed)"
                    ),
                    false => format!(
                        "name a branch, a tag or a commit that is here (`git fetch origin {b}`, then `--affected origin/{b}`), or leave it out for what is not committed"
                    ),
                };
                return Err(format!("--affected: git knows no commit `{b}`\n  fix: {fix}"));
            };
            // Where this branch left the base: what others put there since is not this change.
            // Without a common commit (a shallow clone), everything that differs counts.
            let left = head.and_then(|h| land::git_opt(&app.root, &["merge-base", &at, &h]));
            (left.unwrap_or(at), b.to_string())
        }
    };
    let files = changed_files(app, &from).map_err(|e| format!("--affected: {e}\n  fix: `kumi test` runs everything without asking git"))?;
    let is_helper = |f: &&String| f.starts_with("helpers/") && f.ends_with(".rs") && !f.ends_with("_test.rs");
    let gone =
        files.iter().filter(is_helper).filter_map(|f| f.strip_prefix("helpers/")?.strip_suffix(".rs")).filter(|h| !app.helpers.iter().any(|(k, _)| k == h));
    let mut c = Change {
        app,
        links: Links::of(app, &gone.map(str::to_string).collect()),
        base: from,
        blobs: None,
        causes: Vec::new(),
        quiet: Vec::new(),
        compared_schema: false,
        compared_seed: false,
    };
    for f in &files {
        c.file(f);
    }
    // The compiled style sheet has its content in its address, and its content is made from
    // every page: an example that spells the address out depends on all of them.
    if app.ui_css && !files.is_empty() {
        let spells = |s: &&Spec| std::fs::read_to_string(s.dir.join("spec.toml")).is_ok_and(|t| t.contains("/_kumi/app"));
        let hits: Names = app.specs.iter().filter(spells).map(|s| s.id.clone()).collect();
        if !hits.is_empty() {
            c.cause("the address of the compiled style sheet", hits);
        }
    }
    // `kumi check` compiles every helper with whatever scripts it checks, and so does the
    // compiler beside `--quick`: without a script to check, a helper that no longer compiles
    // would go unsaid. `kumi test` compiles only the helpers its scripts use.
    let selects_scripts = c.causes.iter().flat_map(|c| &c.hits).any(|id| !id.starts_with("helpers/"));
    if asks != Asks::Test
        && !selects_scripts
        && let Some(s) = app.specs.first()
        && files.iter().any(|f| is_helper(&f))
    {
        c.cause("helpers no script uses, compiled with one of them", Names::from([s.id.clone()]));
    }
    let ids = c.causes.iter().flat_map(|c| c.hits.iter().cloned()).collect();
    let Change { mut causes, mut quiet, .. } = c;
    let unused = |what: &str| if what.starts_with("helper:") { " (no script uses it; `kumi check` compiles it)" } else { "" };
    quiet.extend(causes.iter().filter(|c| c.hits.is_empty()).map(|c| format!("{}{}", c.what, unused(&c.what))));
    causes.retain(|c| !c.hits.is_empty());
    Ok(Affected { ids, causes, quiet, since })
}

/// Narrow a run of `kumi test` or `kumi check` to what the change since `base` reaches, and say
/// what that is. `false`: there is nothing to run.
pub fn narrow(app: &App, base: Option<&str>, asks: Asks, as_json: bool, opts: &mut crate::driver::Opts) -> Result<bool, String> {
    let found = of(app, base, asks)?;
    found.print(app, as_json);
    if found.scripts() == app.specs.len() {
        return Ok(true);
    }
    if asks != Asks::Check {
        let whole = |shard: &str| app.specs.iter().filter(|s| s.shard == shard).all(|s| found.ids.contains(&s.id));
        // A shard with all its scripts goes by its name: it is then built and remembered whole.
        opts.only = Some(
            found.ids.iter().map(|id| id.split_once('/').filter(|(s, _)| *s != "helpers" && whole(s)).map_or(id.as_str(), |(s, _)| s).to_string()).collect(),
        );
        return Ok(!found.ids.is_empty());
    }
    let shards = found.shards();
    opts.skip.extend(app.specs.iter().filter(|s| !shards.contains(&s.shard)).map(|s| s.shard.clone()));
    Ok(found.scripts() > 0)
}

impl Affected {
    /// How many of the ids are scripts (the others are helpers' unit tests).
    pub fn scripts(&self) -> usize {
        self.ids.iter().filter(|i| !i.starts_with("helpers/")).count()
    }

    pub fn shards(&self) -> Names {
        self.ids.iter().filter_map(|i| i.split_once('/')).map(|(s, _)| s.to_string()).collect()
    }

    /// Say which scripts were selected and why, before they run.
    pub fn print(&self, app: &App, as_json: bool) {
        let total = app.specs.len();
        if as_json {
            let list = |names: &mut dyn Iterator<Item = &String>| -> String {
                let mut o = String::from("[");
                for (i, n) in names.enumerate() {
                    o.push_str(if i == 0 { "" } else { "," });
                    json::str_into(&mut o, n);
                }
                o.push(']');
                o
            };
            let mut o = String::from("{\"event\":\"affected\",\"since\":");
            json::str_into(&mut o, &self.since);
            o.push_str(&format!(",\"scripts\":{},\"of\":{total},\"selected\":{},\"why\":[", self.scripts(), list(&mut self.ids.iter())));
            for (i, c) in self.causes.iter().enumerate() {
                o.push_str(if i == 0 { "{\"change\":" } else { ",{\"change\":" });
                json::str_into(&mut o, &c.what);
                o.push_str(&format!(",\"scripts\":{}}}", list(&mut c.hits.iter())));
            }
            o.push_str(&format!("],\"no_effect\":{}}}", list(&mut self.quiet.iter())));
            println!("{o}");
            return;
        }
        let shown = |hits: &Names| {
            if hits.iter().filter(|h| !h.starts_with("helpers/")).count() == total { "every script".to_string() } else { grouped(app, hits, 24) }
        };
        let head = format!("affected: {} of {total} scripts", self.scripts());
        match self.causes.as_slice() {
            [] if self.quiet.is_empty() => println!("{head} (nothing changed since {})", self.since),
            [] => println!("{head} (what changed since {} is in no test: {})", self.since, land::short_list(self.quiet.iter(), 6)),
            [one] => println!("{head} ({} -> {})", one.what, shown(&one.hits)),
            several => {
                println!("{head} ({} changes since {})", several.len(), self.since);
                for c in several.iter().take(20) {
                    println!("  {} -> {}", c.what, shown(&c.hits));
                }
                if several.len() > 20 {
                    println!("  and {} more changes (--json lists them)", several.len() - 20);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_keys_are_read_from_the_schema() {
        let schema = "CREATE TABLE users (id INTEGER PRIMARY KEY);\n\
            CREATE TABLE \"Notes\" (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE, a TEXT CHECK (a IN ('references x', 'b')), kind INTEGER REFERENCES kinds);\n\
            CREATE TABLE pairs (a INTEGER, b INTEGER, PRIMARY KEY (a, b), FOREIGN KEY (a, b) REFERENCES app.other (x, y), c INTEGER);\n\
            ALTER TABLE pairs ADD CONSTRAINT k FOREIGN KEY (c) REFERENCES users (id);\n";
        let found: Vec<String> = references(schema).into_iter().map(|(t, c, p)| format!("{t}.{} -> {p}", c.unwrap_or_default())).collect();
        assert_eq!(found, ["notes.owner_id -> users", "notes.kind -> kinds", "pairs.a, b -> other", "pairs.c -> users"]);
    }

    #[test]
    fn a_seed_statement_names_its_table() {
        let of = |s: &str| seeded(s);
        assert_eq!(of("INSERT INTO users (id) VALUES (1)").as_deref(), Some("users"));
        assert_eq!(of("INSERT OR IGNORE INTO \"Users\" VALUES (1)").as_deref(), Some("users"));
        assert_eq!(of("UPDATE app.users SET a = 1").as_deref(), Some("users"));
        assert_eq!(of("DELETE FROM users").as_deref(), Some("users"));
        assert_eq!(of("WITH x AS (SELECT 1) INSERT INTO users SELECT * FROM x"), None);
        assert_eq!(of("PRAGMA user_version = 3"), None);
    }

    #[test]
    fn statements_are_compared_without_comments_and_with_their_number() {
        let diff = |a: &str, b: &str| changed_statements(a, b);
        assert_eq!(diff("A 1;\n-- x\nB 2;", "A   1;\nB 2; -- y\n"), Some(vec![]));
        assert_eq!(diff("A 1;", "A 1;\nA 1;"), Some(vec!["A 1".to_string()]));
        assert_eq!(diff("A 1;\nB 2;", "A 1;\nC 3;"), Some(vec!["C 3".to_string(), "B 2".to_string()]));
        assert_eq!(diff("A 1;\nB 2;", "B 2;\nA 1;"), None);
        assert_eq!(diff("A; B; A;", "A; C;"), Some(vec!["C".into(), "B".into(), "A".into()]));
    }
}
