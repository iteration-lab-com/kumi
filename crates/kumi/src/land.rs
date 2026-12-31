//! `kumi land`: bring a branch of work onto a target branch by contract instead of by text.
//!
//! Scripts share no code, and every check, build and test result is stored under a hash of
//! its inputs. So two branches only get in each other's way when they touch the same script
//! or the schema, and proving a merge sound means verifying the shards whose inputs changed.
//! `land` works that out from the trees git holds (a blob's id is a hash of its content),
//! lets git combine the files, settles what text merging gets wrong for an Kumi app
//! (migration numbers, statements appended to `schema.sql` by both sides), runs `check` and
//! `test` on the merged tree in a checkout of its own, and only then moves the target branch,
//! with one compare-and-swap. Nothing is pushed, and no remote is needed.
//!
//! Needs git 2.38 or newer (`git merge-tree --write-tree`).
use crate::diag::Diags;
use crate::driver::{self, Mode, Opts};
use kumi_rt::json::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// The oldest git whose `merge-tree` writes a merged tree without a working copy.
const MIN_GIT: (u32, u32) = (2, 38);

// ---------------------------------------------------------------------------------------
// git
// ---------------------------------------------------------------------------------------

fn git_cmd(dir: &Path, args: &[&str]) -> Command {
    // Paths are read from git's output: never quoted, and messages never translated.
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).arg("-c").arg("core.quotePath=false").args(args).env("LC_ALL", "C");
    c
}

/// Standard output of a git command that must succeed.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_cmd(dir, args).output().map_err(|e| format!("cannot run git: {e}\n  fix: install git {}.{} or newer", MIN_GIT.0, MIN_GIT.1))?;
    if !out.status.success() {
        return Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
}

/// The same, or `None` when git says no (a ref that does not exist, a path not in a tree).
pub(crate) fn git_opt(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git_cmd(dir, args).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
}

fn git_with(dir: &Path, args: &[&str], env: &[(&str, &Path)], stdin: Option<&[u8]>) -> Result<String, String> {
    let mut c = git_cmd(dir, args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("cannot run git: {e}"))?;
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(bytes).map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
}

fn git_version() -> Result<(), String> {
    let out =
        Command::new("git").arg("--version").output().map_err(|e| format!("cannot run git: {e}\n  fix: install git {}.{} or newer", MIN_GIT.0, MIN_GIT.1))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // "git version 2.43.0", "git version 2.39.5 (Apple Git-154)"
    let mut nums = text.split_whitespace().nth(2).unwrap_or("").split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let found = (nums.next().unwrap_or(0), nums.next().unwrap_or(0));
    if found < MIN_GIT {
        return Err(format!(
            "`kumi land` needs git {}.{} or newer and found `{}`\n  fix: upgrade git; older versions cannot merge two trees without a working copy",
            MIN_GIT.0,
            MIN_GIT.1,
            text.trim()
        ));
    }
    Ok(())
}

/// Every file of the app in a commit: path inside the app folder to blob id.
pub(crate) fn tree_of(top: &Path, commit: &str, prefix: &str) -> Result<BTreeMap<String, String>, String> {
    let mut args = vec!["ls-tree", "-r", "-z", "--full-tree", commit];
    if !prefix.is_empty() {
        args.push(prefix);
    }
    let out = git_cmd(top, &args).output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-tree {commit} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let mut files = BTreeMap::new();
    for entry in String::from_utf8_lossy(&out.stdout).split('\0').filter(|e| !e.is_empty()) {
        // <mode> SP <type> SP <id> TAB <path>
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let mut m = meta.split(' ');
        let (Some(_mode), Some(kind), Some(id)) = (m.next(), m.next(), m.next()) else { continue };
        if kind == "blob"
            && let Some(rel) = path.strip_prefix(prefix)
        {
            files.insert(rel.to_string(), id.to_string());
        }
    }
    Ok(files)
}

/// A blob's bytes, as git holds them.
pub(crate) fn blob_bytes(top: &Path, id: &str) -> Result<Vec<u8>, String> {
    let out = git_cmd(top, &["cat-file", "blob", id]).output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git cat-file blob {id} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

fn blob(top: &Path, id: &str) -> Result<String, String> {
    let out = git_cmd(top, &["cat-file", "blob", id]).output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git cat-file blob {id} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---------------------------------------------------------------------------------------
// What a side changed
// ---------------------------------------------------------------------------------------

/// `scripts/<shard>/<name>/<file>`: the script's id and the file inside its folder.
fn script_of(path: &str) -> Option<(String, &str)> {
    let rest = path.strip_prefix("scripts/")?;
    let (shard, rest) = rest.split_once('/')?;
    let (name, file) = rest.split_once('/')?;
    (!file.is_empty()).then(|| (format!("{shard}/{name}"), file))
}

/// The files of every script in a tree: id to (file to blob id).
fn scripts_in(tree: &BTreeMap<String, String>) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (path, id) in tree {
        if let Some((script, file)) = script_of(path) {
            out.entry(script).or_default().insert(file.to_string(), id.clone());
        }
    }
    out
}

/// The schema and seed files `kumi.toml` names in a tree.
fn config_of(top: &Path, tree: &BTreeMap<String, String>) -> (String, Option<String>) {
    let table = tree.get("kumi.toml").and_then(|id| blob(top, id).ok()).and_then(|t| t.parse::<toml::Table>().ok());
    let get = |k: &str| table.as_ref().and_then(|t| t.get(k)).and_then(|v| v.as_str()).map(str::to_string);
    (get("schema").unwrap_or_else(|| "schema.sql".into()), get("seed"))
}

pub(crate) fn migration_number(name: &str) -> Option<(u64, usize)> {
    let (digits, rest) = name.strip_suffix(".sql")?.split_once('_')?;
    (digits.len() >= 4 && digits.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty()).then(|| digits.parse().ok().map(|n| (n, digits.len())))?
}

/// What one side changed since the branch began, in the app's own terms.
#[derive(Default, Clone)]
pub struct Change {
    pub scripts_changed: BTreeSet<String>,
    pub scripts_added: BTreeSet<String>,
    pub scripts_removed: BTreeSet<String>,
    /// Which files of each touched script differ, for the diagnostics.
    files: BTreeMap<String, Vec<String>>,
    pub schema: bool,
    pub schema_parts: Vec<String>,
    pub seed: bool,
    pub seed_parts: Vec<String>,
    pub invariants: Vec<String>,
    pub helpers: Vec<String>,
    pub partials: Vec<String>,
    pub fixtures: Vec<String>,
    pub queries: Vec<String>,
    pub types: bool,
    pub config: bool,
    pub migrations_added: Vec<String>,
    /// Migrations that were there when the branch began and are changed or gone.
    pub migrations_changed: Vec<String>,
    pub layouts: Vec<String>,
    pub statics: Vec<String>,
    /// Anything else in the app folder.
    pub other: Vec<String>,
}

impl Change {
    fn touched(&self) -> BTreeSet<String> {
        self.scripts_changed.iter().chain(&self.scripts_added).chain(&self.scripts_removed).cloned().collect()
    }
    fn touches_schema(&self) -> bool {
        self.schema || !self.schema_parts.is_empty()
    }
    /// Files that concern the whole app.
    fn app_wide(&self, schema: &str, seed: Option<&str>) -> Vec<String> {
        let mut v = Vec::new();
        if self.config {
            v.push("kumi.toml".to_string());
        }
        if self.types {
            v.push("types.toml".to_string());
        }
        if self.schema {
            v.push(schema.to_string());
        }
        v.extend(self.schema_parts.iter().cloned());
        if let (true, Some(s)) = (self.seed, seed) {
            v.push(s.to_string());
        }
        v.extend(self.seed_parts.iter().cloned());
        v.extend(self.invariants.iter().cloned());
        v.extend(self.helpers.iter().cloned());
        v.extend(self.partials.iter().cloned());
        v.extend(self.fixtures.iter().cloned());
        v.extend(self.queries.iter().cloned());
        v.extend(self.migrations_added.iter().chain(&self.migrations_changed).map(|m| format!("migrations/{m}")));
        v.extend(self.layouts.iter().chain(&self.statics).cloned());
        v
    }
    fn is_empty(&self) -> bool {
        self.touched().is_empty() && self.app_wide("schema.sql", Some("seed.sql")).is_empty() && self.other.is_empty()
    }
    fn summary(&self, schema: &str, seed: Option<&str>) -> String {
        let mut parts = Vec::new();
        for (set, what) in [(&self.scripts_changed, "changed"), (&self.scripts_added, "added"), (&self.scripts_removed, "removed")] {
            if !set.is_empty() {
                parts.push(format!("{} script{} {what} ({})", set.len(), if set.len() == 1 { "" } else { "s" }, short_list(set.iter(), 6)));
            }
        }
        let wide = self.app_wide(schema, seed);
        if !wide.is_empty() {
            parts.push(format!("app-wide: {}", short_list(wide.iter(), 6)));
        }
        if !self.other.is_empty() {
            parts.push(format!("{} other file{}", self.other.len(), if self.other.len() == 1 { "" } else { "s" }));
        }
        if parts.is_empty() { "nothing in the app".to_string() } else { parts.join("; ") }
    }
    fn json(&self, schema: &str, seed: Option<&str>) -> Json {
        let list = |v: &mut dyn Iterator<Item = &String>| Json::Arr(v.map(|s| Json::Str(s.clone())).collect());
        Json::Obj(vec![
            ("scripts_changed".into(), list(&mut self.scripts_changed.iter())),
            ("scripts_added".into(), list(&mut self.scripts_added.iter())),
            ("scripts_removed".into(), list(&mut self.scripts_removed.iter())),
            ("app_wide".into(), list(&mut self.app_wide(schema, seed).iter())),
            ("other_files".into(), list(&mut self.other.iter())),
        ])
    }
}

pub(crate) fn short_list<'a>(items: impl Iterator<Item = &'a String>, max: usize) -> String {
    let all: Vec<&String> = items.collect();
    let mut s = all.iter().take(max).map(|x| x.as_str()).collect::<Vec<_>>().join(", ");
    if all.len() > max {
        s.push_str(&format!(", and {} more", all.len() - max));
    }
    s
}

fn change(base: &BTreeMap<String, String>, side: &BTreeMap<String, String>, schema: &str, seed: Option<&str>) -> Change {
    let mut c = Change::default();
    let (sb, ss) = (scripts_in(base), scripts_in(side));
    for (id, files) in &ss {
        match sb.get(id) {
            None => {
                c.scripts_added.insert(id.clone());
                c.files.insert(id.clone(), files.keys().cloned().collect());
            }
            Some(old) if old != files => {
                c.scripts_changed.insert(id.clone());
                let names: BTreeSet<&String> = old.keys().chain(files.keys()).filter(|f| old.get(*f) != files.get(*f)).collect();
                c.files.insert(id.clone(), names.into_iter().cloned().collect());
            }
            Some(_) => {}
        }
    }
    for id in sb.keys().filter(|id| !ss.contains_key(*id)) {
        c.scripts_removed.insert(id.clone());
    }
    let paths: BTreeSet<&String> = base.keys().chain(side.keys()).filter(|p| base.get(*p) != side.get(*p)).collect();
    for p in paths {
        if script_of(p).is_some() {
            continue;
        }
        if p == "kumi.toml" {
            c.config = true;
        } else if p == "types.toml" {
            c.types = true;
        } else if p == schema {
            c.schema = true;
        } else if p.strip_prefix("schema/").is_some_and(crate::spec::schema_part) {
            c.schema_parts.push(p.clone());
        } else if Some(p.as_str()) == seed {
            c.seed = true;
        } else if p.strip_prefix("seed/").is_some_and(crate::spec::seed_part) {
            c.seed_parts.push(p.clone());
        } else if p.strip_prefix("invariants/").is_some_and(crate::spec::invariant_part) {
            c.invariants.push(p.clone());
        } else if p.starts_with("helpers/") && p.ends_with(".rs") {
            c.helpers.push(p.clone());
        } else if p.starts_with("partials/") {
            c.partials.push(p.clone());
        } else if p.starts_with("fixtures/") && p.ends_with(".sql") {
            c.fixtures.push(p.clone());
        } else if p == "queries.toml"
            || p.starts_with("queries/")
            || p.strip_prefix("scripts/").and_then(|r| r.split_once('/')).is_some_and(|(_, f)| f == "queries.toml")
        {
            c.queries.push(p.clone());
        } else if let Some(m) = p.strip_prefix("migrations/").filter(|m| m.ends_with(".sql") && !m.contains('/')) {
            match base.contains_key(p) {
                true => c.migrations_changed.push(m.to_string()),
                false => c.migrations_added.push(m.to_string()),
            }
        } else if p.starts_with("layouts/") {
            c.layouts.push(p.clone());
        } else if p.starts_with("static/") {
            c.statics.push(p.clone());
        } else {
            c.other.push(p.clone());
        }
    }
    c
}

// ---------------------------------------------------------------------------------------
// SQL files, statement by statement
// ---------------------------------------------------------------------------------------

/// One statement of a SQL file: its text as written, with the comments and blank lines in
/// front of it, and the same without comments and with spaces collapsed, which is what two
/// statements are compared by.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stmt {
    pub raw: String,
    pub norm: String,
}

/// Split a schema or seed file into statements. Semicolons inside strings, quoted names,
/// comments, dollar-quoted text and a trigger's `BEGIN ... END` do not end one. Returns the
/// statements and what follows the last (comments, blank lines).
pub(crate) fn statements(sql: &str) -> (Vec<Stmt>, String) {
    let b = sql.as_bytes();
    let (mut out, mut raw, mut norm) = (Vec::new(), String::new(), String::new());
    // Current word start byte, and the state keywords feed: inside a trigger body (`BEGIN` in a CREATE), with open CASEs.
    let (mut word_start, mut body, mut cases, mut creates) = (None::<usize>, false, 0u32, false);
    let mut i = 0;
    let space = |norm: &mut String| {
        if !norm.is_empty() && !norm.ends_with(' ') {
            norm.push(' ');
        }
    };
    let finish_word = |word: &str, norm: &str, creates: &mut bool, body: &mut bool, cases: &mut u32| {
        if word.eq_ignore_ascii_case("create") {
            let trimmed = norm.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("create") {
                *creates = true;
            }
        } else if *creates && word.eq_ignore_ascii_case("begin") {
            *body = true;
        } else if *body && word.eq_ignore_ascii_case("case") {
            *cases += 1;
        } else if *body && word.eq_ignore_ascii_case("end") {
            if *cases > 0 {
                *cases -= 1;
            } else {
                *body = false;
            }
        }
    };
    while i < b.len() {
        let byte = b[i];
        let next = b.get(i + 1).copied();
        // Comments: kept in the raw text, left out of what is compared.
        if byte == b'-' && next == Some(b'-') {
            let start = i;
            if let Some(ws) = word_start.take() {
                finish_word(&sql[ws..i], &norm, &mut creates, &mut body, &mut cases);
            }
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            raw.push_str(&sql[start..i]);
            space(&mut norm);
            continue;
        }
        if byte == b'/' && next == Some(b'*') {
            let start = i;
            if let Some(ws) = word_start.take() {
                finish_word(&sql[ws..i], &norm, &mut creates, &mut body, &mut cases);
            }
            let mut depth = 0u32;
            while i < b.len() {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            raw.push_str(&sql[start..i]);
            space(&mut norm);
            continue;
        }
        // Quoted text is copied whole.
        if matches!(byte, b'\'' | b'"' | b'`') {
            let start = i;
            let esc = byte == b'\''
                && i > 0
                && matches!(b[i - 1], b'e' | b'E')
                && (i == 1 || !(b[i - 2].is_ascii_alphanumeric() || b[i - 2] == b'_' || b[i - 2] == b'$'));
            if let Some(ws) = word_start.take() {
                finish_word(&sql[ws..i], &norm, &mut creates, &mut body, &mut cases);
            }
            i += 1;
            while i < b.len() {
                if esc && b[i] == b'\\' {
                    let step = sql[i + 1..].chars().next().map_or(0, char::len_utf8);
                    i += 1 + step;
                    continue;
                }
                if b[i] == byte {
                    if b.get(i + 1) == Some(&byte) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            let text = &sql[start..i];
            raw.push_str(text);
            norm.push_str(text);
            continue;
        }
        if byte == b'$' && word_start.is_none() {
            // $tag$ ... $tag$
            let mut j = i + 1;
            while j < b.len() {
                let ch = sql[j..].chars().next().unwrap();
                if ch.is_alphanumeric() || ch == '_' {
                    j += ch.len_utf8();
                } else {
                    break;
                }
            }
            if b.get(j) == Some(&b'$') {
                let tag = &sql[i..=j];
                let end = sql[j + 1..].find(tag).map_or(b.len(), |at| j + 1 + at + tag.len());
                let text = &sql[i..end];
                raw.push_str(text);
                norm.push_str(text);
                i = end;
                continue;
            }
        }
        let (c, clen) = if byte < 0x80 {
            (byte as char, 1)
        } else {
            let ch = sql[i..].chars().next().unwrap();
            (ch, ch.len_utf8())
        };
        let is_word = c.is_alphanumeric() || c == '_';
        if is_word {
            if word_start.is_none() {
                word_start = Some(i);
            }
            if i + clen == b.len()
                && let Some(ws) = word_start.take()
            {
                finish_word(&sql[ws..i + clen], &norm, &mut creates, &mut body, &mut cases);
            }
        } else if let Some(ws) = word_start.take() {
            finish_word(&sql[ws..i], &norm, &mut creates, &mut body, &mut cases);
        }
        raw.push_str(&sql[i..i + clen]);
        if c.is_whitespace() {
            space(&mut norm);
        } else {
            norm.push_str(&sql[i..i + clen]);
        }
        i += clen;
        if c == ';' && !body && !is_word {
            let n = norm.trim().trim_end_matches(';').trim().to_string();
            if n.is_empty() {
                // A stray semicolon stays with whatever comes next.
                norm.clear();
                continue;
            }
            out.push(Stmt { raw: std::mem::take(&mut raw), norm: n });
            norm.clear();
            (creates, cases) = (false, 0);
        }
    }
    // Text after the last semicolon that is a statement all the same (a file that does not end in one).
    let n = norm.trim().to_string();
    if !n.is_empty() {
        out.push(Stmt { raw: std::mem::take(&mut raw), norm: n });
    }
    (out, raw)
}

/// A name as the database knows it: no quotes, no schema in front, lower case.
fn plain_name(word: &str) -> String {
    let w = word.split('(').next().unwrap_or(word);
    let w = w.rsplit('.').next().unwrap_or(w);
    w.trim_matches(|c| c == '"' || c == '`' || c == '[' || c == ']' || c == ';').to_ascii_lowercase()
}

/// What a schema statement defines (`table:invoices`, `index:invoices_owner`) and the table
/// it is about. `None` for a statement that defines nothing with a name of its own.
pub(crate) fn object_of(norm: &str) -> Option<(String, String)> {
    let spaced = norm.replace('(', " ( ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_ascii_lowercase()).collect();
    let skip =
        ["temp", "temporary", "unlogged", "unique", "or", "replace", "constraint", "concurrently", "if", "not", "exists", "only", "virtual", "materialized"];
    let mut i = 1;
    let next_name = |from: usize| (from..words.len()).find(|j| !skip.contains(&lower[*j].as_str()));
    match lower.first().map(String::as_str) {
        Some("create") => {
            while i < lower.len() && skip.contains(&lower[i].as_str()) {
                i += 1;
            }
            let kind = lower.get(i)?.as_str();
            let name = plain_name(words.get(next_name(i + 1)?)?);
            match kind {
                "table" | "view" => Some((format!("{kind}:{name}"), name)),
                "index" | "trigger" => {
                    let on = lower.iter().position(|w| w == "on")?;
                    let table = plain_name(words.get(next_name(on + 1)?)?);
                    Some((format!("{kind}:{name}"), table))
                }
                _ => None,
            }
        }
        Some("alter") if lower.get(1).map(String::as_str) == Some("table") => {
            let name = plain_name(words.get(next_name(2)?)?);
            Some((format!("alter:{norm}"), name))
        }
        _ => None,
    }
}

/// What a side did to a schema file: the definitions it changed (object to its new statement,
/// empty when dropped), and the tables those are about.
fn schema_delta(base: &str, side: &str) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let (b, s) = (statements(base).0, statements(side).0);
    let has = |list: &[Stmt], n: &str| list.iter().any(|x| x.norm == n);
    let (mut defs, mut tables) = (BTreeMap::new(), BTreeSet::new());
    for st in b.iter().filter(|st| !has(&s, &st.norm)) {
        let (object, table) = object_of(&st.norm).unwrap_or_else(|| (st.norm.clone(), String::new()));
        defs.insert(object, String::new());
        tables.insert(table);
    }
    for st in s.iter().filter(|st| !has(&b, &st.norm)) {
        let (object, table) = object_of(&st.norm).unwrap_or_else(|| (st.norm.clone(), String::new()));
        defs.insert(object, st.norm.clone());
        tables.insert(table);
    }
    tables.remove("");
    (defs, tables)
}

/// Combine two versions of a SQL file that both grew from `base`, statement by statement:
/// the target's file, without what this branch removed, with what this branch redefined put
/// in its place, and with what this branch added at the end, in this branch's order. Text
/// merging refuses the commonest case there is (both sides appended a statement at the end
/// of the file); read as statements it is no conflict.
pub(crate) fn merge_statements(base: &str, ours: &str, theirs: &str) -> String {
    let (b, o) = (statements(base).0, statements(ours).0);
    let (t, tail) = statements(theirs);
    let in_list = |list: &[Stmt], n: &str| list.iter().any(|x| x.norm == n);
    let head = |n: &str| object_of(n).map(|(object, _)| object);
    let mut added: Vec<&Stmt> = o.iter().filter(|st| !in_list(&b, &st.norm) && !in_list(&t, &st.norm)).collect();
    let mut out = String::new();
    for st in &t {
        // Gone on this branch: dropped, or redefined (then the new definition takes its place).
        if in_list(&b, &st.norm) && !in_list(&o, &st.norm) {
            if let Some(at) = head(&st.norm).and_then(|h| added.iter().position(|a| head(&a.norm).as_deref() == Some(h.as_str()))) {
                // The line break before a statement belongs to the statement: the new
                // definition may come from the top of its file and have none.
                let new = added.remove(at);
                if !out.is_empty() && !out.ends_with('\n') && !new.raw.starts_with('\n') {
                    out.push('\n');
                }
                out.push_str(&new.raw);
            }
            continue;
        }
        out.push_str(&st.raw);
    }
    for st in added {
        if !out.is_empty() && !out.ends_with('\n') && !st.raw.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(&st.raw);
    }
    if !tail.trim().is_empty() || !out.ends_with('\n') {
        if !out.ends_with('\n') && !tail.starts_with('\n') {
            out.push('\n');
        }
        out.push_str(tail.trim_start_matches([' ', '\t']));
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// The case statement-by-statement combining cannot settle: a statement of `base` that is gone
/// on both sides, while each side has a new statement the other lacks. That is one statement
/// edited two ways (or replaced on one side and edited on the other), and combining would
/// keep both versions: one seed row twice. Returns the statement that is gone, this branch's
/// new one and the target's new one.
pub(crate) fn edited_on_both_sides(base: &str, ours: &str, theirs: &str) -> Option<(String, String, String)> {
    let (b, o, t) = (statements(base).0, statements(ours).0, statements(theirs).0);
    let in_list = |list: &[Stmt], n: &str| list.iter().any(|x| x.norm == n);
    let gone = b.iter().find(|st| !in_list(&o, &st.norm) && !in_list(&t, &st.norm))?;
    let new_o = o.iter().find(|st| !in_list(&b, &st.norm) && !in_list(&t, &st.norm))?;
    let new_t = t.iter().find(|st| !in_list(&b, &st.norm) && !in_list(&o, &st.norm))?;
    Some((gone.norm.clone(), new_o.norm.clone(), new_t.norm.clone()))
}

// ---------------------------------------------------------------------------------------
// Conflicts
// ---------------------------------------------------------------------------------------

/// Why a branch cannot land as it is: a code, where, both sides, and what to do.
#[derive(Clone, Debug)]
pub struct Conflict {
    pub code: &'static str,
    pub file: String,
    pub msg: String,
    pub ours: String,
    pub theirs: String,
    pub fix: String,
}

impl Conflict {
    fn print(&self, label: &str, branch: &str, target: &str) {
        eprintln!("{label}[{}] {}: {}", self.code, self.file, self.msg);
        if !self.ours.is_empty() {
            eprintln!("  this branch ({branch}): {}", self.ours);
        }
        if !self.theirs.is_empty() {
            eprintln!("  {target}: {}", self.theirs);
        }
        if !self.fix.is_empty() {
            eprintln!("  fix: {}", self.fix);
        }
    }
    fn json(&self) -> Json {
        let s = |x: &str| Json::Str(x.to_string());
        Json::Obj(vec![
            ("code".into(), s(self.code)),
            ("file".into(), s(&self.file)),
            ("message".into(), s(&self.msg)),
            ("ours".into(), s(&self.ours)),
            ("theirs".into(), s(&self.theirs)),
            ("fix".into(), s(&self.fix)),
        ])
    }
}

/// What a script's spec says that another script could collide with or depend on.
struct Claim {
    route: Option<String>,
    job: bool,
}

pub(crate) fn route_shape(route: &str) -> String {
    let (method, path) = route.trim().split_once(' ').unwrap_or(("", route));
    let shape: String = path.trim().split('/').filter(|s| !s.is_empty()).map(|s| if s.starts_with(':') { "/:".to_string() } else { format!("/{s}") }).collect();
    format!("{} {}", method.to_ascii_uppercase(), if shape.is_empty() { "/" } else { &shape })
}

fn claim_of(top: &Path, files: &BTreeMap<String, String>) -> Option<Claim> {
    let t = blob(top, files.get("spec.toml")?).ok()?.parse::<toml::Table>().ok()?;
    let job = t.get("kind").and_then(|v| v.as_str()) == Some("job");
    Some(Claim { route: t.get("route").and_then(|v| v.as_str()).map(route_shape).filter(|_| !job), job })
}

fn files_changed(c: &Change, id: &str) -> String {
    let what = match (c.scripts_added.contains(id), c.scripts_removed.contains(id)) {
        (true, _) => "added it",
        (_, true) => return "removed it".to_string(),
        _ => "changed",
    };
    match c.files.get(id) {
        Some(f) if !f.is_empty() => format!("{what} ({})", f.join(", ")),
        _ => what.to_string(),
    }
}

/// Combine `schema` and sorted `schema/*.sql` fragments from a git tree, matching `spec::read_schema`.
fn full_schema(top: &Path, tree: &BTreeMap<String, String>, schema: &str) -> Result<String, String> {
    let mut out = tree.get(schema).map(|id| blob(top, id)).transpose()?.map(|s| crate::spec::strip_pg_dump_meta(&s)).unwrap_or_default();
    for (path, id) in tree {
        if path != schema && path.strip_prefix("schema/").is_some_and(crate::spec::schema_part) {
            if !out.is_empty() {
                out.push_str("\n;\n");
            }
            out.push_str(&crate::spec::strip_pg_dump_meta(&blob(top, id)?));
        }
    }
    Ok(out)
}

/// Everything that can be decided from the three trees, before any merge is tried.
#[allow(clippy::too_many_arguments)]
fn static_conflicts(
    top: &Path,
    trees: [&BTreeMap<String, String>; 3],
    ours: &Change,
    theirs: &Change,
    schema: &str,
    branch: &str,
    target: &str,
) -> Result<Vec<Conflict>, String> {
    let [base, mine, their] = trees;
    let mut out = Vec::new();
    let (so, st) = (scripts_in(mine), scripts_in(their));
    // E301: one script, two authors.
    for id in ours.touched().intersection(&theirs.touched()) {
        if so.get(id) == st.get(id) {
            continue; // both made the same change
        }
        out.push(Conflict {
            code: "E301",
            file: format!("scripts/{id}"),
            msg: "the same script was changed on both sides".into(),
            ours: files_changed(ours, id),
            theirs: files_changed(theirs, id),
            fix: format!(
                "a script has one author at a time. Bring the other side in (`git merge {target}`), settle scripts/{id}/ by hand so that it does what both changes meant, run `kumi test {id}`, commit, and land again"
            ),
        });
    }
    // E305: a route or a job's name taken by two different scripts.
    let claims = |side: &Change, scripts: &BTreeMap<String, BTreeMap<String, String>>| -> Vec<(String, Claim)> {
        side.scripts_added.iter().chain(&side.scripts_changed).filter_map(|id| Some((id.clone(), claim_of(top, scripts.get(id)?)?))).collect()
    };
    let (co, ct) = (claims(ours, &so), claims(theirs, &st));
    for (a, ca) in &co {
        for (b, cb) in ct.iter().filter(|(b, _)| b != a) {
            if let (Some(ra), Some(rb)) = (&ca.route, &cb.route)
                && ra == rb
            {
                out.push(Conflict {
                    code: "E305",
                    file: format!("scripts/{a}/spec.toml"),
                    msg: format!("route {ra} is claimed twice"),
                    ours: format!("{a} takes it"),
                    theirs: format!("{b} takes it"),
                    fix: format!("give scripts/{a} another route, or bring `{target}` in (`git merge {target}`) and remove the script that should not have it"),
                });
            }
            if ca.job && cb.job && a.replace('/', "_") == b.replace('/', "_") {
                out.push(Conflict {
                    code: "E305",
                    file: format!("scripts/{a}/spec.toml"),
                    msg: format!("the job name `{}` is claimed twice (scripts queue a job as cx.jobs.<shard>_<name>)", a.replace('/', "_")),
                    ours: format!("job {a}"),
                    theirs: format!("job {b}"),
                    fix: format!("rename scripts/{a}"),
                });
            }
        }
    }
    // E302: one definition in the schema (including schema/*.sql fragments), changed two ways.
    if ours.touches_schema() && theirs.touches_schema() {
        let (b, o, t) = (full_schema(top, base, schema)?, full_schema(top, mine, schema)?, full_schema(top, their, schema)?);
        let (defs_o, _) = schema_delta(&b, &o);
        let (defs_t, _) = schema_delta(&b, &t);
        for (object, def_o) in &defs_o {
            if let Some(def_t) = defs_t.get(object).filter(|d| *d != def_o) {
                let show = |d: &str| if d.is_empty() { "dropped it".to_string() } else { d.to_string() };
                let name =
                    object.split_once(':').map_or(object.as_str(), |(kind, name)| if kind == "alter" { name } else { object.as_str() }).replace(':', " ");
                out.push(Conflict {
                    code: "E302",
                    file: schema.to_string(),
                    msg: format!("both sides changed the definition of {name}"),
                    ours: show(def_o),
                    theirs: show(def_t),
                    fix: format!(
                        "one definition has to hold both changes. Bring the other side in (`git merge {target}`), write the definition both sides need in {schema}, replace this branch's migration with `kumi migrate new <name>`, run `kumi test`, commit, and land again"
                    ),
                });
            }
        }
    }
    // E304: history both sides rewrote. (Two new migrations with one number are not a conflict: see `renumber`.)
    for m in ours.migrations_changed.iter().filter(|m| theirs.migrations_changed.contains(m)) {
        let path = format!("migrations/{m}");
        if mine.get(&path) != their.get(&path) {
            let did = |tree: &BTreeMap<String, String>| if tree.contains_key(&path) { "changed it" } else { "removed it" }.to_string();
            out.push(Conflict {
                code: "E304",
                file: path.clone(),
                msg: "a migration that existed when this branch began was changed on both sides".into(),
                ours: did(mine),
                theirs: did(their),
                fix: format!("take `{target}`'s version of the file (`git checkout {target} -- <path>`) and put this branch's change in a new migration: `kumi migrate new <name>`"),
            });
        }
    }
    let _ = branch;
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// The merged tree
// ---------------------------------------------------------------------------------------

/// A tree being edited through an index file of its own, never the checkout's.
struct Edit<'a> {
    top: &'a Path,
    index: PathBuf,
}

impl<'a> Edit<'a> {
    fn open(top: &'a Path, scratch: &Path, tree: &str) -> Result<Edit<'a>, String> {
        let index = scratch.join(format!("merge-index-{}", std::process::id()));
        let _ = std::fs::remove_file(&index);
        let e = Edit { top, index };
        e.run(&["read-tree", tree], None)?;
        Ok(e)
    }
    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
        git_with(self.top, args, &[("GIT_INDEX_FILE", &self.index)], stdin)
    }
    fn put(&self, path: &str, id: &str) -> Result<(), String> {
        self.run(&["update-index", "--add", "--cacheinfo", &format!("100644,{id},{path}")], None).map(|_| ())
    }
    fn write(&self, path: &str, content: &str) -> Result<(), String> {
        let id = git_with(self.top, &["hash-object", "-w", "--stdin"], &[], Some(content.as_bytes()))?;
        self.put(path, &id)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        self.run(&["update-index", "--force-remove", "--", path], None).map(|_| ())
    }
    fn tree(&self) -> Result<String, String> {
        self.run(&["write-tree"], None)
    }
}

impl Drop for Edit<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.index);
        let _ = std::fs::remove_file(self.index.with_extension("lock"));
    }
}

/// New migrations of this branch that must run after the target's new ones: `(old, new)` names.
/// A migration that has landed may already have run on a real database, so it keeps its
/// number, and this branch's take the numbers after the target's highest.
fn renumber(ours: &Change, theirs: &Change, my_tree: &BTreeMap<String, String>, their_tree: &BTreeMap<String, String>) -> Vec<(String, String)> {
    // A migration the target has under the same name with the same bytes (a cherry-pick) is
    // the target's already: it lands once, under the number it has there.
    let same = |m: &String| {
        let path = format!("migrations/{m}");
        my_tree.get(&path).is_some_and(|id| their_tree.get(&path) == Some(id))
    };
    let mut mine: Vec<(u64, usize, &String)> =
        ours.migrations_added.iter().filter(|m| !same(m)).filter_map(|m| migration_number(m).map(|(n, w)| (n, w, m))).collect();
    mine.sort();
    let top_theirs = their_tree.keys().filter_map(|p| p.strip_prefix("migrations/")).filter_map(migration_number).map(|(n, _)| n).max();
    let theirs_new = theirs.migrations_added.iter().filter_map(|m| migration_number(m)).map(|(n, _)| n).max();
    let (Some(first), Some(top), Some(_)) = (mine.first().map(|m| m.0), top_theirs, theirs_new) else { return Vec::new() };
    // Already after everything the target has, and no name taken twice: nothing to do.
    if first > top && !mine.iter().any(|(_, _, m)| their_tree.contains_key(&format!("migrations/{m}"))) {
        return Vec::new();
    }
    let mut next = top;
    mine.iter()
        .map(|(_, width, m)| {
            next += 1;
            let rest = m.split_once('_').map_or("", |(_, r)| r);
            ((*m).clone(), format!("{next:0width$}_{rest}", width = *width))
        })
        .filter(|(old, new)| old != new)
        .collect()
}

struct Merged {
    tree: String,
    resolved: Vec<Conflict>,
    conflicts: Vec<Conflict>,
}

/// Let git combine the two commits, then settle what git reads as text and an Kumi app
/// reads otherwise: migration numbers, and SQL files both sides added statements to.
#[allow(clippy::too_many_arguments)]
fn merge(
    top: &Path,
    prefix: &str,
    scratch: &Path,
    commits: (&str, &str),
    trees: [&BTreeMap<String, String>; 3],
    ours: &Change,
    theirs: &Change,
    files: (&str, Option<&str>),
    target: &str,
) -> Result<Merged, String> {
    let [base, mine, their] = trees;
    let (our_commit, their_commit) = commits;
    let out = git_cmd(top, &["merge-tree", "--write-tree", "--name-only", "--no-messages", their_commit, our_commit])
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines();
    let tree = lines.next().unwrap_or("").trim().to_string();
    if !matches!(out.status.code(), Some(0) | Some(1)) || tree.len() < 40 {
        return Err(format!("git merge-tree failed: {}{}", String::from_utf8_lossy(&out.stderr).trim(), text.trim()));
    }
    let mut unmerged: BTreeSet<String> = lines.map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    let (mut resolved, mut conflicts) = (Vec::new(), Vec::new());
    let moves = renumber(ours, theirs, mine, their);
    let (schema, seed) = files;
    let mut sql_files: Vec<String> =
        [Some(schema), seed].into_iter().flatten().filter(|f| unmerged.contains(&format!("{prefix}{f}"))).map(str::to_string).collect();
    for p in &unmerged {
        if let Some(rel) = p.strip_prefix(prefix)
            && (rel.strip_prefix("schema/").is_some_and(crate::spec::schema_part) || rel.strip_prefix("seed/").is_some_and(crate::spec::seed_part))
            && !sql_files.iter().any(|x| x == rel)
        {
            sql_files.push(rel.to_string());
        }
    }
    let mut final_tree = tree.clone();
    if !moves.is_empty() || !sql_files.is_empty() {
        let edit = Edit::open(top, scratch, &tree)?;
        // Every old name is cleared before any new name is written: one file's new name can
        // be another's old one (`0002_fix` to `0003_fix` while `0003_fix` goes to `0004_fix`).
        for (old, _) in &moves {
            let from = format!("migrations/{old}");
            if !mine.contains_key(&from) {
                continue;
            }
            // The old name goes back to what the target has under it, if anything.
            match their.get(&from) {
                Some(theirs_id) => edit.put(&format!("{prefix}{from}"), theirs_id)?,
                None => edit.remove(&format!("{prefix}{from}"))?,
            }
        }
        for (old, new) in &moves {
            let (from, to) = (format!("migrations/{old}"), format!("migrations/{new}"));
            let Some(id) = mine.get(&from) else { continue };
            edit.put(&format!("{prefix}{to}"), id)?;
            unmerged.remove(&format!("{prefix}{from}"));
            let number = |m: &str| m.split('_').next().unwrap_or("").to_string();
            resolved.push(Conflict {
                code: "E304",
                file: to.clone(),
                msg: format!("renumbered from {old}: `{target}` gained migrations since this branch began, and a landed migration keeps its number"),
                ours: format!("added {old}"),
                theirs: format!(
                    "its newest migration is {}",
                    their.keys().filter_map(|p| p.strip_prefix("migrations/")).filter(|m| migration_number(m).is_some()).max().map_or("", |m| m)
                ),
                fix: format!("nothing: it now runs as number {} after the target's. `git merge {target}` brings the new name into this branch", number(new)),
            });
        }
        for f in &sql_files {
            let f = f.as_str();
            let path = format!("{prefix}{f}");
            let text = |tree: &BTreeMap<String, String>| tree.get(f).map(|id| blob(top, id)).transpose().map(|t| t.unwrap_or_default());
            let (base_text, my_text, their_text) = (text(base)?, text(mine)?, text(their)?);
            unmerged.remove(&path);
            if let Some((gone, new_ours, new_theirs)) = edited_on_both_sides(&base_text, &my_text, &their_text) {
                let short = |st: &str| if st.chars().count() > 200 { format!("{}...", st.chars().take(200).collect::<String>()) } else { st.to_string() };
                conflicts.push(Conflict {
                    code: "E302",
                    file: f.to_string(),
                    msg: format!(
                        "both sides changed the same statement, each its own way, so the two cannot be combined statement by statement. The statement neither side has any more: {}",
                        short(&gone)
                    ),
                    ours: short(&new_ours),
                    theirs: short(&new_theirs),
                    fix: format!(
                        "land one side and bring the other up to it by hand: `git rebase {target}` (or `git merge {target}`) on this branch, settle {f} so it holds the one statement both need, commit, and land again"
                    ),
                });
                continue;
            }
            edit.write(&path, &merge_statements(&base_text, &my_text, &their_text))?;
            resolved.push(Conflict {
                code: "E302",
                file: f.to_string(),
                msg: "both sides changed this file in different statements; they were combined statement by statement (text merging could not: both edits touch the same lines)".into(),
                ours: String::new(),
                theirs: String::new(),
                fix: format!("nothing: the result is the target's file with this branch's statements added. `git merge {target}` will ask you to settle the same lines by hand; take both sides"),
            });
        }
        final_tree = edit.tree()?;
    }
    // The components' lock: a list of components, combined component by component. Two
    // branches that each added one both wrote the end of the file, and neither is wrong.
    // A migration of this branch that was renumbered above is followed by the entry that named it.
    let lock = format!("{prefix}{}", crate::component::LOCK);
    if mine.contains_key(crate::component::LOCK) && (unmerged.contains(&lock) || !moves.is_empty()) {
        let text = |tree: &BTreeMap<String, String>| tree.get(crate::component::LOCK).map(|id| blob(top, id)).transpose().map(|t| t.unwrap_or_default());
        let (base_text, my_text, their_text) = (text(base)?, text(mine)?, text(their)?);
        let was_unmerged = unmerged.remove(&lock);
        match crate::component::merge_locks(&base_text, &my_text, &their_text, &moves) {
            Ok(merged) => {
                let edit = Edit::open(top, scratch, &final_tree)?;
                edit.write(&lock, &merged)?;
                final_tree = edit.tree()?;
                if was_unmerged {
                    resolved.push(Conflict {
                        code: "E306",
                        file: crate::component::LOCK.to_string(),
                        msg: "both sides added or updated components; the lock was combined component by component (as text, both wrote the same lines)".into(),
                        ours: String::new(),
                        theirs: String::new(),
                        fix: format!("nothing: it lists the components of both sides. `git merge {target}` will ask you to settle the same lines by hand; take both"),
                    });
                }
            }
            Err(name) if name.contains(crate::component::LOCK) => return Err(name),
            Err(name) => conflicts.push(Conflict {
                code: "E306",
                file: crate::component::LOCK.to_string(),
                msg: format!("both sides added or updated the component `{name}`, each its own way"),
                ours: String::new(),
                theirs: String::new(),
                fix: format!(
                    "a component is added once: bring the other side in (`git merge {target}`), keep one side's copy of `{name}` (its scripts, components/{name}/ and its entry in the lock), run `kumi test`, commit, and land again"
                ),
            }),
        }
    }
    for path in unmerged {
        conflicts.push(Conflict {
            code: "E306",
            file: path.strip_prefix(prefix).map_or_else(|| format!("(outside the app) {path}"), str::to_string),
            msg: "changed on both sides, and git could not combine the two versions".into(),
            ours: String::new(),
            theirs: String::new(),
            fix: format!("bring the other side in (`git merge {target}`), settle the file by hand, commit, and land again"),
        });
    }
    Ok(Merged { tree: final_tree, resolved, conflicts })
}

// ---------------------------------------------------------------------------------------
// Verifying the merged tree
// ---------------------------------------------------------------------------------------

/// One landing at a time per target: a lock on a file under the repository's own folder. The
/// kernel holds it for as long as this process has the file open. A landing that is killed
/// lets go of it at once, and one that is only stopped (suspended, a laptop asleep) keeps its
/// turn however long that takes: nobody else may write into the checkout it verifies in.
struct Turn(#[allow(dead_code)] std::fs::File);

impl Turn {
    fn take(file: &Path) -> Result<Turn, String> {
        let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let started = Instant::now();
        let mut said = false;
        loop {
            match held.try_lock() {
                Ok(()) => return Ok(Turn(held)),
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(e)) => return Err(format!("{}: cannot lock it: {e}", file.display())),
            }
            if !said && started.elapsed().as_millis() > 1500 {
                eprintln!("kumi land: waiting for another landing onto the same branch to finish...");
                said = true;
            }
            if started.elapsed().as_secs() > 1800 {
                return Err(format!("timed out waiting for another `kumi land` (it holds {})", file.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// What verifying the merged tree found.
#[derive(Default)]
pub struct Verified {
    pub ok: bool,
    pub scripts: usize,
    pub shards: usize,
    /// Shards whose tests ran in this landing, and shards whose pass was already on record.
    pub shards_verified: usize,
    pub shards_known: usize,
    pub units_compiled: usize,
    pub units_cached: usize,
    pub tests_passed: usize,
    pub millis: u128,
    pub conflicts: Vec<Conflict>,
}

/// Write `tree`'s app folder into the landing checkout: only the files that differ from what
/// the checkout holds are touched, so the compiler's own state for unchanged shards survives.
pub(crate) fn checkout(common: &Path, home: &Path, tree: &str, prefix: &str) -> Result<PathBuf, String> {
    let app = home.join("app");
    std::fs::create_dir_all(&app).map_err(|e| format!("{}: {e}", app.display()))?;
    let subtree = match prefix.trim_end_matches('/') {
        "" => tree.to_string(),
        p => git(common, &["rev-parse", "--verify", &format!("{tree}:{p}")])?,
    };
    let (git_dir, work) = (format!("--git-dir={}", common.display()), format!("--work-tree={}", app.display()));
    let index = home.join("index");
    let read = |extra: &[&str]| {
        let mut args = vec![git_dir.as_str(), work.as_str(), "read-tree"];
        args.extend_from_slice(extra);
        args.push(&subtree);
        git_with(&app, &args, &[("GIT_INDEX_FILE", &index)], None)
    };
    if read(&["--reset", "-u"]).is_err() {
        // An index left half written, or files changed behind its back: start the checkout over.
        let _ = std::fs::remove_file(&index);
        for e in std::fs::read_dir(&app).into_iter().flatten().flatten().filter(|e| e.file_name() != ".kumi") {
            let _ = if e.path().is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        }
        read(&["--reset", "-u"])?;
    }
    // A file of the checkout that was removed or edited behind the index's back is written
    // again; files the index knows to be as they should be are left alone.
    git_with(&app, &[git_dir.as_str(), work.as_str(), "checkout-index", "-a", "-f", "-q"], &[("GIT_INDEX_FILE", &index)], None)?;
    Ok(app)
}

/// The files of the landing checkout that are not as `tree` has them: asked once the tree is
/// verified, so that what was compiled and tested is known to be what lands. Whatever writes
/// into the checkout meanwhile (another program, a landing that got past the turn some way
/// nobody thought of) is found here. The compiler's own folder, `.kumi`, is not looked at.
fn checkout_differs(common: &Path, home: &Path, tree: &str, prefix: &str) -> Result<Vec<String>, String> {
    let app = home.join("app");
    let subtree = match prefix.trim_end_matches('/') {
        "" => tree.to_string(),
        p => git(common, &["rev-parse", "--verify", &format!("{tree}:{p}")])?,
    };
    let (git_dir, work) = (format!("--git-dir={}", common.display()), format!("--work-tree={}", app.display()));
    let index = home.join("index");
    // The index holds what was written; a file is read again when its time or size differs.
    let _ = git_with(&app, &[git_dir.as_str(), work.as_str(), "update-index", "-q", "--refresh"], &[("GIT_INDEX_FILE", &index)], None);
    let changed = git_with(&app, &[git_dir.as_str(), work.as_str(), "diff-index", "--name-only", &subtree], &[("GIT_INDEX_FILE", &index)], None)?;
    Ok(changed.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// A script named in compiler or test output: `scripts/<shard>/<name>/`.
fn scripts_named(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find("scripts/") {
        rest = &rest[at + 8..];
        let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        let mut parts = rest.splitn(3, '/');
        if let (Some(shard), Some(name), Some(_)) = (parts.next(), parts.next(), parts.next())
            && ident(shard)
            && ident(name)
        {
            out.insert(format!("{shard}/{name}"));
        }
    }
    out
}

/// What the two sides did, as far as explaining a failed verification needs it.
struct Sides<'a> {
    ours: &'a Change,
    theirs: &'a Change,
    tables_ours: &'a BTreeSet<String>,
    tables_theirs: &'a BTreeSet<String>,
    branch: &'a str,
    target: &'a str,
}

impl Sides<'_> {
    /// A failure in `script`, in landing terms: a table changed under it (E303), a route
    /// taken twice (E305), or the merged app simply does not pass (`fallback`).
    fn explain(&self, script: Option<&str>, tables: &BTreeSet<String>, code: &str, file: &str, what: &str, fallback: &'static str) -> Conflict {
        let (branch, target) = (self.branch, self.target);
        if code == "E007" {
            return Conflict {
                code: "E305",
                file: file.to_string(),
                msg: format!("a route is claimed twice once both sides are together: {what}"),
                ours: String::new(),
                theirs: String::new(),
                fix: format!("bring `{target}` in (`git merge {target}`), give one of the two scripts another route, run `kumi check`, commit, and land again"),
            };
        }
        if let Some(id) = script {
            let mine = self.ours.touched().contains(id);
            let hit = |changed: &BTreeSet<String>| tables.intersection(changed).cloned().collect::<Vec<_>>();
            let (under_mine, under_theirs) = (hit(self.tables_theirs), hit(self.tables_ours));
            if mine && !under_mine.is_empty() {
                return Conflict {
                    code: "E303",
                    file: file.to_string(),
                    msg: format!(
                        "table `{}`, which this script uses, was changed on `{target}` since this branch began, and the script no longer passes: {what}",
                        under_mine.join("`, `")
                    ),
                    ours: format!("{} scripts/{id}", if self.ours.scripts_added.contains(id) { "added" } else { "changed" }),
                    theirs: format!("changed the definition of `{}`", under_mine.join("`, `")),
                    fix: format!("bring the new schema in (`git merge {target}`), fix the script against it (`kumi test {id}`), commit, and land again"),
                };
            }
            if !mine && !under_theirs.is_empty() {
                return Conflict {
                    code: "E303",
                    file: file.to_string(),
                    msg: format!("this branch changed table `{}`, and a script on `{target}` that uses it no longer passes: {what}", under_theirs.join("`, `")),
                    ours: format!("changed the definition of `{}`", under_theirs.join("`, `")),
                    theirs: format!("{} scripts/{id}", if self.theirs.touched().contains(id) { "landed a change to" } else { "has" }),
                    fix: format!(
                        "bring `{target}` in (`git merge {target}`), fix scripts/{id} against this branch's schema (`kumi test {id}`), commit, and land again"
                    ),
                };
            }
        }
        Conflict {
            code: fallback,
            file: file.to_string(),
            msg: what.to_string(),
            ours: String::new(),
            theirs: String::new(),
            fix: match self.theirs.is_empty() {
                true => format!(
                    "`{target}` has not changed since this branch began, so the branch does not pass on its own: run `kumi test` in `{branch}`, fix what it reports, commit, and land again"
                ),
                false => format!("bring `{target}` in (`git merge {target}`), run `kumi test` in `{branch}`, fix what it reports, commit, and land again"),
            },
        }
    }
}

/// What checking and testing an app's folder found: how much there was, how much of it was
/// work, and the first thing that stopped it. `kumi land` proves a merged tree with it, and
/// `kumi add` the app with a component in it.
#[derive(Default)]
pub(crate) struct Proof {
    /// The app as it was read, when `kumi.toml` could be read at all.
    pub app: Option<crate::spec::App>,
    pub scripts: usize,
    pub shards: usize,
    /// Shards whose tests ran now, and shards whose pass was already on record.
    pub shards_verified: usize,
    pub shards_known: usize,
    pub units_compiled: usize,
    pub units_cached: usize,
    pub tests_passed: usize,
    pub stopped: Option<Stopped>,
}

/// Why an app's folder did not pass.
pub(crate) enum Stopped {
    /// The app could not be read: the problems with `kumi.toml` or its format.
    Unreadable(Vec<crate::diag::Diag>),
    /// The spec, SQL and migration checks, or generating a shard's code, found these.
    Diags(Vec<crate::diag::Diag>),
    /// The compile check failed, with the compiler's output.
    Check(String),
    /// A test failed, with its output.
    Test(String),
}

/// `check` and `test` on an app's folder. Shards whose inputs are the ones a pass is on
/// record for do no work: that is the build cache's doing, here as everywhere.
pub(crate) fn prove(app_dir: &Path, quiet: bool) -> Proof {
    let mut p = Proof::default();
    let mut d = Diags::default();
    let Some(mut app) = crate::spec::load(app_dir, &mut d) else {
        p.stopped = Some(Stopped::Unreadable(d.list));
        return p;
    };
    if crate::sort_problems(&d).0 == 0 {
        let skip: BTreeSet<String> = crate::sort_problems(&d).1.into_keys().collect();
        crate::sql::check(&mut app, &skip, &mut d);
    }
    if crate::sort_problems(&d).0 == 0 {
        crate::migrate::check(&app, &mut d);
    }
    if crate::sort_problems(&d).0 == 0 {
        crate::css::prepare(&mut app);
        crate::islands::prepare(&mut app, &mut d);
    }
    p.scripts = app.specs.len();
    let errors = |d: &Diags| d.list.iter().filter(|x| x.severity == crate::diag::Severity::Error && !x.msg.starts_with("warning")).cloned().collect::<Vec<_>>();
    if !d.list.is_empty() {
        let list = errors(&d);
        if !list.is_empty() {
            (p.app, p.stopped) = (Some(app), Some(Stopped::Diags(list)));
            return p;
        }
        // Warnings only: shown, and the proof goes on.
        if !quiet {
            d.print(false);
        }
    }
    let opts = Opts { release: false, fresh: false, filter: None, skip: BTreeSet::new(), only: None };
    for mode in [Mode::Check, Mode::Test] {
        let mut gen_diags = Diags::default();
        let ran = driver::run(&app, mode, &opts, &mut gen_diags);
        if mode == Mode::Test {
            crate::pg::sweep_tests();
        }
        if !gen_diags.ok() {
            p.stopped = Some(Stopped::Diags(errors(&gen_diags)));
            break;
        }
        match ran {
            Err(e) => {
                p.stopped = Some(if mode == Mode::Check { Stopped::Check(e) } else { Stopped::Test(e) });
                break;
            }
            Ok(r) if mode == Mode::Check => {
                p.shards = r.shards;
                p.units_compiled += r.built;
                p.units_cached += r.cached;
            }
            Ok(r) => {
                p.units_compiled += r.built;
                p.units_cached += r.cached;
                p.shards_verified = r.tests_run;
                p.shards_known = r.tests_cached;
                p.tests_passed = r.tests_passed;
            }
        }
    }
    if p.stopped.is_none() {
        driver::prune(app_dir);
    }
    p.app = Some(app);
    p
}

/// `check` and `test` on the merged tree, with what stopped it said in landing terms.
fn verify(app_dir: &Path, sides: &Sides, quiet: bool) -> Verified {
    let started = Instant::now();
    let mut v = Verified::default();
    let p = prove(app_dir, quiet);
    (v.scripts, v.shards, v.shards_verified, v.shards_known) = (p.scripts, p.shards, p.shards_verified, p.shards_known);
    (v.units_compiled, v.units_cached, v.tests_passed) = (p.units_compiled, p.units_cached, p.tests_passed);
    let tables_of = |id: &str| -> BTreeSet<String> {
        p.app.as_ref().and_then(|app| app.specs.iter().find(|s| s.id == id)).map(|s| s.reads.union(&s.writes).cloned().collect()).unwrap_or_default()
    };
    let failed = |text: String, fallback: &'static str, v: &mut Verified| {
        let named = scripts_named(&text);
        let first = named.iter().next().cloned();
        let tables: BTreeSet<String> = named.iter().flat_map(|id| tables_of(id)).collect();
        let file = first.as_ref().map_or("the merged app".to_string(), |id| format!("scripts/{id}"));
        v.conflicts.push(sides.explain(first.as_deref(), &tables, "", &file, text.trim_end(), fallback));
    };
    match p.stopped {
        None => {
            v.ok = true;
            v.millis = started.elapsed().as_millis();
        }
        Some(Stopped::Unreadable(list)) => {
            v.conflicts = list.iter().map(|x| sides.explain(None, &BTreeSet::new(), x.code, &x.file, &format!("[{}] {}", x.code, x.msg), "E310")).collect();
        }
        Some(Stopped::Diags(list)) => {
            for x in &list {
                let script = script_of(&x.file).map(|(id, _)| id);
                let what = match &x.fix {
                    Some(f) => format!("[{}] {} (fix: {f})", x.code, x.msg),
                    None => format!("[{}] {}", x.code, x.msg),
                };
                v.conflicts.push(sides.explain(script.as_deref(), &script.as_deref().map(tables_of).unwrap_or_default(), x.code, &x.file, &what, "E310"));
            }
        }
        Some(Stopped::Check(e)) => failed(e, "E310", &mut v),
        Some(Stopped::Test(e)) => failed(e, "E311", &mut v),
    }
    v
}

// ---------------------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------------------

/// The repository's main branch: what `origin/HEAD` points at when there is a remote, then
/// `main`, `master`, and git's configured default.
fn default_target(top: &Path) -> Option<String> {
    let local = |name: &str| git_opt(top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).map(|_| name.to_string());
    git_opt(top, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"])
        .and_then(|r| local(r.strip_prefix("origin/").unwrap_or(&r)))
        .or_else(|| local("main"))
        .or_else(|| local("master"))
        .or_else(|| git_opt(top, &["config", "--get", "init.defaultBranch"]).and_then(|b| local(b.trim())))
}

/// Files in the app folder that git does not have as the branch has them: they would not land.
pub(crate) fn not_committed(root: &Path, schema: &str, seed: Option<&str>) -> Result<Vec<String>, String> {
    let out = git_cmd(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--", "."]).output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("git status failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut entries = text.split('\0').filter(|e| !e.is_empty());
    let mut files = Vec::new();
    while let Some(e) = entries.next() {
        if e.len() < 4 {
            continue;
        }
        let (state, path) = (&e[..2], &e[3..]);
        if state.starts_with('R') || state.starts_with('C') {
            entries.next(); // the name it was renamed from
        }
        let rel = path.strip_prefix(prefix.as_str()).unwrap_or(path);
        if rel.starts_with(".kumi/") || rel.contains("/.kumi/") {
            continue;
        }
        // A file git has never seen counts when it is part of the app as kumi reads it.
        let part_of_app = rel.starts_with("scripts/")
            || rel.starts_with("migrations/")
            || rel.starts_with("schema/")
            || rel.starts_with("invariants/")
            || rel.starts_with("seed/")
            || rel.starts_with("helpers/")
            || rel.starts_with("partials/")
            || rel.starts_with("layouts/")
            || rel.starts_with("fixtures/")
            || rel.starts_with("queries/")
            || rel.starts_with("static/")
            || rel == "kumi.toml"
            || rel == "types.toml"
            || rel == "queries.toml"
            || rel == schema
            || Some(rel) == seed;
        if state != "??" || part_of_app {
            files.push(rel.to_string());
        }
    }
    Ok(files)
}

fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    format!("{s}-{}", &kumi_rt::sha::hex(&kumi_rt::sha::sha256(name.as_bytes()))[..8])
}

fn commit_message(branch: &str, ours: &Change, merged: &Merged, v: &Verified, schema: &str, seed: Option<&str>) -> String {
    let n = ours.touched().len();
    let mut title = format!("Land {branch}: ");
    let mut parts = Vec::new();
    for (set, what) in [(&ours.scripts_changed, "changed"), (&ours.scripts_added, "added"), (&ours.scripts_removed, "removed")] {
        if !set.is_empty() {
            parts.push(format!("{} script{} {what}", set.len(), if set.len() == 1 { "" } else { "s" }));
        }
    }
    let wide = ours.app_wide(schema, seed);
    if !wide.is_empty() {
        parts.push(if wide.len() == 1 { wide[0].clone() } else { format!("{} app-wide files", wide.len()) });
    }
    if parts.is_empty() {
        parts.push("no change to the app".to_string());
    }
    title.push_str(&parts.join(", "));
    if n == 1 && wide.is_empty() {
        title.push_str(&format!(" ({})", ours.touched().iter().next().unwrap()));
    }
    let mut body = String::new();
    for (set, what) in [(&ours.scripts_changed, "Scripts changed"), (&ours.scripts_added, "Scripts added"), (&ours.scripts_removed, "Scripts removed")] {
        if !set.is_empty() {
            body.push_str(&format!("{what}: {}\n", set.iter().cloned().collect::<Vec<_>>().join(", ")));
        }
    }
    if !wide.is_empty() {
        body.push_str(&format!("App-wide: {}\n", wide.join(", ")));
    }
    for r in &merged.resolved {
        body.push_str(&format!("Settled while landing [{}] {}: {}\n", r.code, r.file, r.msg));
    }
    body.push_str(&format!(
        "\nLanded by kumi land: check and test passed on the merged tree ({} scripts in {} shards; {} shard{} verified, {} known already; {} tests on record).\n",
        v.scripts,
        v.shards,
        v.shards_verified,
        if v.shards_verified == 1 { "" } else { "s" },
        v.shards_known,
        v.tests_passed
    ));
    format!("{title}\n\n{body}")
}

/// The worktree that has `branch` checked out, if any.
fn checked_out_at(top: &Path, branch: &str) -> Option<PathBuf> {
    let list = git_opt(top, &["worktree", "list", "--porcelain"])?;
    let mut at = None;
    for line in list.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            at = Some(PathBuf::from(p));
        } else if line.strip_prefix("branch ") == Some(&format!("refs/heads/{branch}")) {
            return at;
        }
    }
    None
}

pub struct LandArgs {
    pub target: Option<String>,
    pub check_only: bool,
    pub json: bool,
}

/// The decision, as data.
struct Decision {
    branch: String,
    target: String,
    base: String,
    ours_commit: String,
    theirs_commit: String,
    ours: Change,
    theirs: Change,
    schema: String,
    seed: Option<String>,
    conflicts: Vec<Conflict>,
    resolved: Vec<Conflict>,
    verified: Option<Verified>,
    landed: Option<String>,
    would_land: bool,
    note: String,
    millis: u128,
}

impl Decision {
    fn json(&self) -> String {
        let s = |x: &str| Json::Str(x.to_string());
        let n = |x: usize| Json::Int(x as i64);
        let verify = match &self.verified {
            None => Json::Null,
            Some(v) => Json::Obj(vec![
                ("ok".into(), Json::Bool(v.ok)),
                ("scripts".into(), n(v.scripts)),
                ("shards".into(), n(v.shards)),
                ("shards_verified".into(), n(v.shards_verified)),
                ("shards_known".into(), n(v.shards_known)),
                ("units_compiled".into(), n(v.units_compiled)),
                ("units_cached".into(), n(v.units_cached)),
                ("tests_passed".into(), n(v.tests_passed)),
                ("ms".into(), Json::Int(v.millis as i64)),
            ]),
        };
        let all: Vec<&Conflict> = self.conflicts.iter().chain(self.verified.iter().flat_map(|v| &v.conflicts)).collect();
        Json::Obj(vec![
            ("branch".into(), s(&self.branch)),
            ("target".into(), s(&self.target)),
            ("base".into(), s(&self.base)),
            ("branch_commit".into(), s(&self.ours_commit)),
            ("target_commit".into(), s(&self.theirs_commit)),
            ("branch_changes".into(), self.ours.json(&self.schema, self.seed.as_deref())),
            ("target_changes".into(), self.theirs.json(&self.schema, self.seed.as_deref())),
            ("conflicts".into(), Json::Arr(all.iter().map(|c| c.json()).collect())),
            ("resolved".into(), Json::Arr(self.resolved.iter().map(|c| c.json()).collect())),
            ("verify".into(), verify),
            ("can_land".into(), Json::Bool(self.would_land)),
            ("landed".into(), Json::Bool(self.landed.is_some())),
            ("commit".into(), self.landed.as_deref().map_or(Json::Null, s)),
            ("note".into(), s(&self.note)),
            ("ms".into(), Json::Int(self.millis as i64)),
        ])
        .to_text()
    }
}

/// `kumi land [target] [--check] [--json]`. Exit code 0: landed (or, with `--check`, it
/// would). 1: a conflict or a failed verification; the target did not move. 2: `land` could
/// not work at all (no repository, no such branch, git too old).
pub fn command(root: &Path, a: &LandArgs) -> i32 {
    match run(root, a) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("kumi land: {e}");
            2
        }
    }
}

fn run(root: &Path, a: &LandArgs) -> Result<i32, String> {
    let started = Instant::now();
    git_version()?;
    let top = PathBuf::from(git(root, &["rev-parse", "--show-toplevel"]).map_err(|_| {
        format!("{} is not inside a git repository\n  fix: `git init`, commit the app, and work on a branch; `kumi land` needs no remote", root.display())
    })?);
    let prefix = git(root, &["rev-parse", "--show-prefix"])?;
    let common = PathBuf::from(git(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
    let ours_commit = git(root, &["rev-parse", "--verify", "HEAD"]).map_err(|_| "this branch has no commit yet\n  fix: commit the app first".to_string())?;
    let branch = git_opt(root, &["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_else(|| ours_commit[..12].to_string());
    let target = match a.target.clone().or_else(|| default_target(&top)) {
        Some(t) => t,
        None => return Err("cannot tell which branch to land on: there is no `main` or `master` here\n  fix: name it: `kumi land <branch>`".into()),
    };
    let target_ref = format!("refs/heads/{target}");
    let theirs_commit = git(&top, &["rev-parse", "--verify", "--quiet", &format!("{target_ref}^{{commit}}")])
        .map_err(|_| format!("there is no local branch `{target}`\n  fix: `git branch {target} <commit>` creates it; `kumi land <branch>` names another"))?;
    let say = |line: String| {
        if !a.json {
            println!("{line}");
        }
    };
    if branch == target {
        return Err(format!("this checkout is on `{target}` itself\n  fix: run `kumi land` from the branch that holds the work (`git switch <branch>`)"));
    }
    let Some(base) = git_opt(&top, &["merge-base", &ours_commit, &theirs_commit]) else {
        return Err(format!(
            "`{branch}` and `{target}` share no history, so there is nothing to tell their changes apart by\n  fix: start the branch from `{target}`"
        ));
    };
    let (tb, to, tt) = (tree_of(&top, &base, &prefix)?, tree_of(&top, &ours_commit, &prefix)?, tree_of(&top, &theirs_commit, &prefix)?);
    let (schema, seed) = config_of(&top, &to);
    let (ours, theirs) = (change(&tb, &to, &schema, seed.as_deref()), change(&tb, &tt, &schema, seed.as_deref()));
    let mut dec = Decision {
        branch: branch.clone(),
        target: target.clone(),
        base: base.clone(),
        ours_commit: ours_commit.clone(),
        theirs_commit: theirs_commit.clone(),
        ours: ours.clone(),
        theirs: theirs.clone(),
        schema: schema.clone(),
        seed: seed.clone(),
        conflicts: Vec::new(),
        resolved: Vec::new(),
        verified: None,
        landed: None,
        would_land: false,
        note: String::new(),
        millis: 0,
    };
    let finish = |mut dec: Decision, code: i32| -> Result<i32, String> {
        dec.millis = started.elapsed().as_millis();
        if a.json {
            println!("{}", dec.json());
        }
        Ok(code)
    };
    say(format!("kumi land: `{branch}` onto `{target}` (they parted at {})", &base[..10]));
    if base == ours_commit {
        dec.note = format!("nothing to land: `{target}` already has every commit of `{branch}`");
        say(format!("  {}", dec.note));
        return finish(dec, 0);
    }
    // What is not committed is not part of the branch, and would silently stay behind.
    let loose = not_committed(root, &schema, seed.as_deref())?;
    if !loose.is_empty() {
        let c = Conflict {
            code: "E300",
            file: loose[0].clone(),
            msg: format!(
                "{} file{} in the app folder {} not committed, so {} would not land: {}",
                loose.len(),
                if loose.len() == 1 { "" } else { "s" },
                if loose.len() == 1 { "is" } else { "are" },
                if loose.len() == 1 { "it" } else { "they" },
                short_list(loose.iter(), 8)
            ),
            ours: String::new(),
            theirs: String::new(),
            fix: "commit them (`git add -A . && git commit`), or put aside what should not land yet, then land again".into(),
        };
        c.print("error", &branch, &target);
        dec.conflicts.push(c);
        return finish(dec, 1);
    }
    say(format!("  this branch: {}", ours.summary(&schema, seed.as_deref())));
    say(format!("  {target} since: {}", if theirs.is_empty() { "nothing".to_string() } else { theirs.summary(&schema, seed.as_deref()) }));

    let conflicts = static_conflicts(&top, [&tb, &to, &tt], &ours, &theirs, &schema, &branch, &target)?;
    let refuse = |mut dec: Decision, conflicts: Vec<Conflict>| -> Result<i32, String> {
        for c in &conflicts {
            c.print("conflict", &branch, &target);
        }
        eprintln!("kumi land: {} conflict{}; `{target}` was not moved", conflicts.len(), if conflicts.len() == 1 { "" } else { "s" });
        dec.conflicts.extend(conflicts);
        finish(dec, 1)
    };
    if !conflicts.is_empty() {
        return refuse(dec, conflicts);
    }

    // One landing at a time per target: the checkout the merged tree is verified in is shared.
    let home = common.join("kumi-land").join(slug(&format!("{prefix}@{target}")));
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let _turn = Turn::take(&home.join("turn"))?;
    // The target may have moved while this landing waited its turn: start over from where it is now.
    let now = git(&top, &["rev-parse", "--verify", &format!("{target_ref}^{{commit}}")])?;
    if now != theirs_commit {
        drop(_turn);
        return run(root, a);
    }
    let merged = merge(&top, &prefix, &home, (&ours_commit, &theirs_commit), [&tb, &to, &tt], &ours, &theirs, (&schema, seed.as_deref()), &target)?;
    if !merged.conflicts.is_empty() {
        return refuse(dec, merged.conflicts);
    }
    for r in &merged.resolved {
        if !a.json {
            println!("  settled[{}] {}: {}", r.code, r.file, r.msg);
        }
    }
    dec.resolved = merged.resolved.clone();

    let app_dir = checkout(&common, &home, &merged.tree, &prefix)?;
    // The tables each side changed in the schema (including schema/*.sql): what a failed check is explained by.
    let (sb, so, st) = (
        full_schema(&top, &tb, &schema).unwrap_or_default(),
        full_schema(&top, &to, &schema).unwrap_or_default(),
        full_schema(&top, &tt, &schema).unwrap_or_default(),
    );
    let (t_ours, t_theirs) = (schema_delta(&sb, &so).1, schema_delta(&sb, &st).1);
    let sides = Sides { ours: &ours, theirs: &theirs, tables_ours: &t_ours, tables_theirs: &t_theirs, branch: &branch, target: &target };
    let v = verify(&app_dir, &sides, a.json);
    // What was verified has to be what lands: the checkout is compared with the merged tree
    // once more. If it differs, the result above, pass or fail, is about other files.
    let strays = checkout_differs(&common, &home, &merged.tree, &prefix)?;
    if !strays.is_empty() {
        let c = Conflict {
            code: "E307",
            file: target.clone(),
            msg: format!(
                "the files that were verified are not the files of this landing: {} changed in the landing's checkout ({}) while it was being verified",
                strays.iter().take(5).cloned().collect::<Vec<_>>().join(", "),
                app_dir.display()
            ),
            ours: String::new(),
            theirs: String::new(),
            fix: "land again: the checkout is written anew. If it happens again, something else writes into that folder; nothing but `kumi land` should"
                .to_string(),
        };
        c.print("conflict", &branch, &target);
        eprintln!("kumi land: `{target}` was not moved");
        dec.conflicts.push(c);
        return finish(dec, 1);
    }
    if !v.ok {
        for c in &v.conflicts {
            c.print("conflict", &branch, &target);
        }
        eprintln!("kumi land: the merged app does not pass; `{target}` was not moved");
        dec.verified = Some(v);
        return finish(dec, 1);
    }
    say(format!(
        "  verified: {} scripts in {} shards · {} shard{} compiled and tested for this landing, {} known already · {} tests on record · {} ms",
        v.scripts,
        v.shards,
        v.shards_verified,
        if v.shards_verified == 1 { "" } else { "s" },
        v.shards_known,
        v.tests_passed,
        v.millis
    ));
    dec.would_land = true;
    if a.check_only {
        dec.note = format!("`{branch}` can land on `{target}`; --check moves nothing");
        say(format!("kumi land: ok · {} · {} ms", dec.note, started.elapsed().as_millis()));
        dec.verified = Some(v);
        return finish(dec, 0);
    }

    let message = commit_message(&branch, &ours, &merged, &v, &schema, seed.as_deref());
    let commit = git_with(&top, &["commit-tree", &merged.tree, "-p", &theirs_commit, "-p", &ours_commit, "-F", "-"], &[], Some(message.as_bytes()))
        .map_err(|e| format!("{e}\n  fix: git needs to know who commits: `git config user.name ...` and `git config user.email ...`"))?;
    // The move is one compare-and-swap: it happens only if the target is still where it was
    // when the merged tree was made, and then it happens whole.
    let moved = match checked_out_at(&top, &target) {
        // A checkout of the target follows it, the way a fast-forward does; git refuses when
        // that would overwrite something not committed there, or when the branch moved.
        Some(wt) => git(&wt, &["merge", "--ff-only", "--quiet", &commit]).map(|_| ()).map_err(|e| (e, Some(wt))),
        None => git(&top, &["update-ref", "-m", &format!("kumi land: {branch}"), &target_ref, &commit, &theirs_commit]).map(|_| ()).map_err(|e| (e, None)),
    };
    if let Err((e, wt)) = moved {
        let c = Conflict {
            code: "E307",
            file: target.clone(),
            msg: format!("`{target}` could not be moved: {}", e.lines().last().unwrap_or(&e).trim()),
            ours: String::new(),
            theirs: match &wt {
                Some(p) => format!("checked out at {}", p.display()),
                None => "moved while this landing was being verified".to_string(),
            },
            fix: match wt {
                Some(p) => format!("commit or put aside the changes in {} that touch the files being landed, then land again", p.display()),
                None => "land again: the next run starts from where the branch is now".to_string(),
            },
        };
        c.print("conflict", &branch, &target);
        eprintln!("kumi land: `{target}` was not moved");
        dec.conflicts.push(c);
        dec.would_land = false;
        dec.verified = Some(v);
        return finish(dec, 1);
    }
    dec.landed = Some(commit.clone());
    dec.note = format!("`{target}` moved from {} to {}; nothing was pushed", &theirs_commit[..10], &commit[..10]);
    say(format!(
        "kumi land: ok · landed as {} · `{target}` {} → {} · nothing was pushed · total {} ms",
        &commit[..10],
        &theirs_commit[..10],
        &commit[..10],
        started.elapsed().as_millis()
    ));
    dec.verified = Some(v);
    finish(dec, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sql_file_is_split_where_statements_end() {
        let sql = "-- tables\nCREATE TABLE a (id INTEGER PRIMARY KEY, note TEXT DEFAULT 'x;y');\n\n/* an index; with a semicolon */\nCREATE INDEX a_note ON a (note);\nCREATE TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE a SET note = CASE WHEN note = '' THEN 'e' ELSE note END;\n  DELETE FROM a WHERE id < 0;\nEND;\nINSERT INTO a (note) VALUES ($q$ a; b $q$);\n-- the end\n";
        let (st, tail) = statements(sql);
        let norms: Vec<&str> = st.iter().map(|s| s.norm.as_str()).collect();
        assert_eq!(norms.len(), 4, "{norms:#?}");
        assert_eq!(norms[0], "CREATE TABLE a (id INTEGER PRIMARY KEY, note TEXT DEFAULT 'x;y')");
        assert_eq!(norms[1], "CREATE INDEX a_note ON a (note)");
        assert!(norms[2].starts_with("CREATE TRIGGER t AFTER INSERT ON a BEGIN") && norms[2].ends_with("END"), "{}", norms[2]);
        assert_eq!(norms[3], "INSERT INTO a (note) VALUES ($q$ a; b $q$)");
        assert_eq!(tail, "\n-- the end\n");
        // Nothing is lost: the pieces, put back together, are the file.
        assert_eq!(st.iter().map(|s| s.raw.as_str()).collect::<String>() + &tail, sql);
        // Comments and spacing do not make two statements differ.
        assert_eq!(statements("create  table a (\n  id int -- the key\n);").0[0].norm, "create table a ( id int )");
    }

    #[test]
    fn a_schema_statement_names_what_it_defines() {
        let of = |s: &str| object_of(s).unwrap();
        assert_eq!(of("CREATE TABLE IF NOT EXISTS \"Invoices\" (id INTEGER)"), ("table:invoices".to_string(), "invoices".to_string()));
        assert_eq!(of("CREATE UNIQUE INDEX inv_owner ON invoices(owner_id)"), ("index:inv_owner".to_string(), "invoices".to_string()));
        assert_eq!(of("create trigger bump after update on public.invoices begin select 1; end"), ("trigger:bump".to_string(), "invoices".to_string()));
        assert_eq!(of("CREATE VIEW open AS SELECT 1").0, "view:open");
        assert_eq!(of("ALTER TABLE ONLY invoices ADD COLUMN x INT").1, "invoices");
        assert!(object_of("INSERT INTO a VALUES (1)").is_none());
        let (defs, tables) =
            schema_delta("CREATE TABLE a (id INT);\nCREATE TABLE b (id INT);\n", "CREATE TABLE a (id INT, n INT);\nCREATE INDEX b_id ON b (id);\n");
        assert_eq!(tables.into_iter().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(defs.get("table:a").map(String::as_str), Some("CREATE TABLE a (id INT, n INT)"));
        assert_eq!(defs.get("table:b").map(String::as_str), Some(""));
    }

    #[test]
    fn two_sides_that_append_to_a_sql_file_are_combined() {
        let base = "CREATE TABLE a (id INTEGER PRIMARY KEY);\nCREATE TABLE gone (id INTEGER);\n";
        let ours = "CREATE TABLE a (id INTEGER PRIMARY KEY, n INTEGER);\n\n-- tags\nCREATE TABLE tags (id INTEGER PRIMARY KEY);\n";
        let theirs = "CREATE TABLE a (id INTEGER PRIMARY KEY);\nCREATE TABLE gone (id INTEGER);\nCREATE TABLE labels (id INTEGER PRIMARY KEY);\n";
        let merged = merge_statements(base, ours, theirs);
        assert_eq!(
            merged,
            "CREATE TABLE a (id INTEGER PRIMARY KEY, n INTEGER);\nCREATE TABLE labels (id INTEGER PRIMARY KEY);\n\n-- tags\nCREATE TABLE tags (id INTEGER PRIMARY KEY);\n"
        );
        // What both added once is there once.
        let same = merge_statements("", "INSERT INTO a VALUES (1);\n", "INSERT INTO a VALUES (1);\nINSERT INTO a VALUES (2);\n");
        assert_eq!(same, "INSERT INTO a VALUES (1);\nINSERT INTO a VALUES (2);\n");
    }

    #[test]
    fn one_statement_edited_on_both_sides_is_found_and_additions_are_not() {
        let base = "INSERT INTO a VALUES (1, 'x');\nINSERT INTO a VALUES (2, 'y');\n";
        // The same row, two ways.
        let found = edited_on_both_sides(
            base,
            "INSERT INTO a VALUES (1, 'ours');\nINSERT INTO a VALUES (2, 'y');\n",
            "INSERT INTO a VALUES (1, 'theirs');\nINSERT INTO a VALUES (2, 'y');\n",
        );
        assert_eq!(
            found,
            Some((
                "INSERT INTO a VALUES (1, 'x')".to_string(),
                "INSERT INTO a VALUES (1, 'ours')".to_string(),
                "INSERT INTO a VALUES (1, 'theirs')".to_string()
            ))
        );
        // Both sides only added, one side only edited, both made the same edit, both only
        // removed, or one removed what the other edited away too and added nothing: no conflict.
        let add = |more: &str| format!("{base}{more}");
        assert_eq!(edited_on_both_sides(base, &add("INSERT INTO a VALUES (3, 'o');\n"), &add("INSERT INTO a VALUES (4, 't');\n")), None);
        assert_eq!(
            edited_on_both_sides(base, "INSERT INTO a VALUES (1, 'ours');\nINSERT INTO a VALUES (2, 'y');\n", &add("INSERT INTO a VALUES (4, 't');\n")),
            None
        );
        let same = "INSERT INTO a VALUES (1, 'both');\nINSERT INTO a VALUES (2, 'y');\n";
        assert_eq!(edited_on_both_sides(base, same, same), None);
        assert_eq!(edited_on_both_sides(base, "INSERT INTO a VALUES (2, 'y');\n", "INSERT INTO a VALUES (2, 'y');\n"), None);
        assert_eq!(
            edited_on_both_sides(base, "INSERT INTO a VALUES (2, 'y');\n", "INSERT INTO a VALUES (1, 'theirs');\nINSERT INTO a VALUES (2, 'y');\n"),
            None
        );
        // Comments and spacing are not a difference.
        assert_eq!(
            edited_on_both_sides(base, "-- note\nINSERT INTO a   VALUES (1, 'x');\nINSERT INTO a VALUES (2, 'y');\n", &add("INSERT INTO a VALUES (4, 't');\n")),
            None
        );
    }

    #[test]
    fn new_migrations_take_the_numbers_after_the_targets() {
        let tree = |names: &[&str]| names.iter().map(|n| (format!("migrations/{n}"), "x".to_string())).collect::<BTreeMap<_, _>>();
        // This branch's files, with bytes of their own.
        let own = |names: &[&str]| names.iter().map(|n| (format!("migrations/{n}"), "o".to_string())).collect::<BTreeMap<_, _>>();
        let side = |names: &[&str]| Change { migrations_added: names.iter().map(|s| s.to_string()).collect(), ..Change::default() };
        // Both added number 3: this branch's becomes 4.
        let moves = renumber(
            &side(&["0003_tags.sql"]),
            &side(&["0003_labels.sql"]),
            &own(&["0003_tags.sql"]),
            &tree(&["0001_init.sql", "0002_x.sql", "0003_labels.sql"]),
        );
        assert_eq!(moves, [("0003_tags.sql".to_string(), "0004_tags.sql".to_string())]);
        // Two of this branch's, behind two of the target's: they keep their order.
        let moves = renumber(
            &side(&["0003_a.sql", "0004_b.sql"]),
            &side(&["0003_c.sql", "0004_d.sql"]),
            &own(&["0003_a.sql", "0004_b.sql"]),
            &tree(&["0003_c.sql", "0004_d.sql"]),
        );
        assert_eq!(moves, [("0003_a.sql".to_string(), "0005_a.sql".to_string()), ("0004_b.sql".to_string(), "0006_b.sql".to_string())]);
        // The target gained none, or this branch's already come after: nothing moves.
        assert!(renumber(&side(&["0003_a.sql"]), &side(&[]), &own(&["0003_a.sql"]), &tree(&["0002_x.sql"])).is_empty());
        assert!(renumber(&side(&["0005_a.sql"]), &side(&["0004_c.sql"]), &own(&["0005_a.sql"]), &tree(&["0004_c.sql"])).is_empty());
        // The same name with other bytes on the target: this branch's moves behind it.
        let moves = renumber(&side(&["0003_a.sql"]), &side(&["0003_a.sql"]), &own(&["0003_a.sql"]), &tree(&["0003_a.sql"]));
        assert_eq!(moves, [("0003_a.sql".to_string(), "0004_a.sql".to_string())]);
        // The same name with the same bytes (picked onto the target): it is one migration and
        // stays where it is; a second one of this branch still moves behind it.
        assert!(renumber(&side(&["0003_a.sql"]), &side(&["0003_a.sql"]), &tree(&["0003_a.sql"]), &tree(&["0003_a.sql"])).is_empty());
        let mut both = tree(&["0003_a.sql"]);
        both.extend(own(&["0003_b.sql"]));
        let moves = renumber(&side(&["0003_a.sql", "0003_b.sql"]), &side(&["0003_a.sql"]), &both, &tree(&["0003_a.sql"]));
        assert_eq!(moves, [("0003_b.sql".to_string(), "0004_b.sql".to_string())]);
    }

    #[test]
    fn a_route_is_compared_by_shape_and_scripts_are_found_in_output() {
        assert_eq!(route_shape("POST /invoices/:id/send"), route_shape("post /invoices/:invoice/send"));
        assert_ne!(route_shape("GET /a"), route_shape("POST /a"));
        assert_eq!(route_shape("GET /"), "GET /");
        let named = scripts_named("error[E0609]: no field `note`\n --> ./scripts/notes/find/body.rs:2:5\ntests failed in scripts/notes/add/spec.toml");
        assert_eq!(named.into_iter().collect::<Vec<_>>(), ["notes/add", "notes/find"]);
        assert_eq!(script_of("scripts/a/b/spec.toml"), Some(("a/b".to_string(), "spec.toml")));
        assert_eq!(script_of("scripts/a/readme.md"), None);
    }

    #[test]
    fn postgres_escape_string_semicolons_do_not_split_statements() {
        let (stmts, tail) = statements(r"CREATE TABLE a (b TEXT DEFAULT E'\';'); CREATE TABLE c (d INT);");
        assert_eq!(stmts.len(), 2, "{stmts:?}");
        assert_eq!(stmts[0].raw.trim(), r"CREATE TABLE a (b TEXT DEFAULT E'\';');");
        assert_eq!(stmts[1].raw.trim(), "CREATE TABLE c (d INT);");
        assert!(tail.trim().is_empty());
    }
}
