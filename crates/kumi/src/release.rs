//! Releases as script hashes.
//!
//! `kumi build --release` writes a manifest next to the binary: for every script the hash
//! of its spec, its body and its view, the shard artifact it was compiled into, the hashes of
//! the schema and of each migration, and what built it. Two manifests say exactly what a
//! deploy changes (`kumi release diff`), and because a script shares no code with any
//! other, one script can be taken back to an older release while everything else stays
//! (`kumi release rollback`).
//!
//! A manifest holds hashes, not sources: it is small and can lie next to the binary on a
//! server without giving the code away. The sources are found in git, by the commit the
//! manifest records, and compared with its hashes before they are used, so what is rebuilt
//! is what was built or nothing at all.
use crate::diag::Diags;
use crate::driver::{self, Mode, Opts};
use crate::land;
use crate::spec::App;
use kumi_rt::json::Json;
use kumi_rt::{checksum, sha};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn hash(bytes: &[u8]) -> String {
    sha::hex(&checksum::sha256(bytes))
}

/// One script in a release: the hashes of its three files.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Script {
    pub spec: String,
    pub body: String,
    /// Empty for a script without a view.
    pub view: String,
    /// The key of the shard library the script was compiled into.
    pub artifact: String,
}

impl Script {
    /// One hash for the script as a whole.
    fn hash(&self) -> String {
        hash(format!("{}\n{}\n{}", self.spec, self.body, self.view).as_bytes())
    }
}

/// What a manifest file says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Manifest {
    pub app: String,
    pub database: String,
    pub cli: String,
    /// A checksum of everything the CLI and the runtime were built from.
    pub build: String,
    pub runtime: String,
    pub rustc: String,
    pub binary: String,
    pub binary_sha256: String,
    pub binary_bytes: u64,
    /// The app-wide files with their hashes: `kumi.toml`, the schema file, the seed file,
    /// layouts and static files.
    pub files: BTreeMap<String, String>,
    /// The name of the schema file among `files`.
    pub schema_file: String,
    pub migrations: BTreeMap<String, String>,
    pub shards: BTreeMap<String, String>,
    pub scripts: BTreeMap<String, Script>,
    /// The commit the app was built from, the app's folder inside the repository, and whether
    /// every file of the app was committed. Empty when the app is not in a git repository.
    pub git: String,
    pub path: String,
    pub clean: bool,
    /// Scripts that are not as the commit has them: script to the commit it was taken from.
    pub overrides: BTreeMap<String, String>,
}

fn quote(s: &str) -> String {
    let mut out = String::new();
    kumi_rt::json::str_into(&mut out, s);
    out
}

impl Manifest {
    pub fn to_toml(&self) -> String {
        let mut t = String::from(
            "# Written by `kumi build --release`. It says what is in the binary next to it:\n# `kumi release diff <old> <new>` compares two of these, `kumi release rollback` rebuilds from one.\nkumi_manifest = 1\n",
        );
        for (k, v) in [
            ("app", &self.app),
            ("database", &self.database),
            ("cli", &self.cli),
            ("build", &self.build),
            ("runtime", &self.runtime),
            ("rustc", &self.rustc),
            ("binary", &self.binary),
            ("binary_sha256", &self.binary_sha256),
            ("schema_file", &self.schema_file),
        ] {
            t.push_str(&format!("{k} = {}\n", quote(v)));
        }
        t.push_str(&format!("binary_bytes = {}\n", self.binary_bytes));
        if !self.git.is_empty() {
            t.push_str(&format!("\n[source]\ngit = {}\npath = {}\nclean = {}\n", quote(&self.git), quote(&self.path), self.clean));
        }
        let table = |t: &mut String, name: &str, map: &BTreeMap<String, String>| {
            if !map.is_empty() {
                t.push_str(&format!("\n[{name}]\n"));
                for (k, v) in map {
                    t.push_str(&format!("{} = {}\n", quote(k), quote(v)));
                }
            }
        };
        table(&mut t, "overrides", &self.overrides);
        table(&mut t, "files", &self.files);
        table(&mut t, "migrations", &self.migrations);
        table(&mut t, "shards", &self.shards);
        for (id, s) in &self.scripts {
            t.push_str(&format!("\n[scripts.{}]\nspec = {}\nbody = {}\n", quote(id), quote(&s.spec), quote(&s.body)));
            if !s.view.is_empty() {
                t.push_str(&format!("view = {}\n", quote(&s.view)));
            }
            t.push_str(&format!("hash = {}\nartifact = {}\n", quote(&s.hash()), quote(&s.artifact)));
        }
        t
    }

    pub fn read(path: &Path) -> Result<Manifest, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
            .map_err(|e| format!("{}: {e}\n  fix: name a manifest that `kumi build --release` wrote (.kumi/release/<app>.manifest.toml)", path.display()))
    }

    pub fn parse(text: &str) -> Result<Manifest, String> {
        let t = text.parse::<toml::Table>().map_err(|e| format!("not a manifest: {e}"))?;
        if t.get("kumi_manifest").and_then(|v| v.as_integer()) != Some(1) {
            return Err("not a release manifest of a format this kumi reads (kumi_manifest = 1)".into());
        }
        let s = |tab: &toml::Table, k: &str| tab.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let map = |k: &str| -> BTreeMap<String, String> {
            t.get(k)
                .and_then(|v| v.as_table())
                .map(|tab| tab.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
                .unwrap_or_default()
        };
        let mut scripts = BTreeMap::new();
        for (id, v) in t.get("scripts").and_then(|v| v.as_table()).into_iter().flatten() {
            let Some(tab) = v.as_table() else { continue };
            scripts.insert(id.clone(), Script { spec: s(tab, "spec"), body: s(tab, "body"), view: s(tab, "view"), artifact: s(tab, "artifact") });
        }
        let source = t.get("source").and_then(|v| v.as_table());
        Ok(Manifest {
            app: s(&t, "app"),
            database: s(&t, "database"),
            cli: s(&t, "cli"),
            build: s(&t, "build"),
            runtime: s(&t, "runtime"),
            rustc: s(&t, "rustc"),
            binary: s(&t, "binary"),
            binary_sha256: s(&t, "binary_sha256"),
            binary_bytes: t.get("binary_bytes").and_then(|v| v.as_integer()).unwrap_or(0) as u64,
            schema_file: s(&t, "schema_file"),
            files: map("files"),
            migrations: map("migrations"),
            shards: map("shards"),
            scripts,
            git: source.map(|x| s(x, "git")).unwrap_or_default(),
            path: source.map(|x| s(x, "path")).unwrap_or_default(),
            clean: source.and_then(|x| x.get("clean")).and_then(|v| v.as_bool()).unwrap_or(false),
            overrides: map("overrides"),
        })
    }
}

/// The manifest of the release build `report` describes. The spec and view texts are read
/// from the checkout here; the bodies are the bytes that were compiled.
pub fn manifest(app: &App, report: &driver::Report, binary: &Path) -> Result<Manifest, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let keys: BTreeMap<&str, &str> = report.artifacts.iter().map(|(n, k)| (n.as_str(), k.as_str())).collect();
    let config = read(&app.root.join("kumi.toml"))?;
    let table = String::from_utf8_lossy(&config).parse::<toml::Table>().unwrap_or_default();
    let named = |k: &str| table.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let schema_file = named("schema").unwrap_or_else(|| "schema.sql".into());
    let mut files = BTreeMap::from([("kumi.toml".to_string(), hash(&config)), (schema_file.clone(), hash(app.schema.as_bytes()))]);
    if let (Some(f), Some(seed)) = (&app.seed_file, &app.seed) {
        files.insert(f.clone(), hash(seed.as_bytes()));
    }
    fn walk_files(base: &Path, dir: &Path, prefix: &str, out: &mut BTreeMap<String, String>) -> Result<(), String> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Ok(()) };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else { continue };
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk_files(base, &p, prefix, out)?;
            } else if meta.is_file()
                && let Ok(rel) = p.strip_prefix(base)
            {
                let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                out.insert(format!("{prefix}/{}", rel.to_string_lossy().replace('\\', "/")), hash(&bytes));
            }
        }
        Ok(())
    }
    for top in ["types.toml", "queries.toml"] {
        let full = app.root.join(top);
        if full.is_file() {
            files.insert(top.to_string(), hash(&read(&full)?));
        }
    }
    for dir in ["layouts", "partials", "helpers", "static", "shared", "lib", "queries", "fixtures"] {
        let full = app.root.join(dir);
        walk_files(&full, &full, dir, &mut files)?;
    }
    for s in &app.specs {
        if s.island.is_some() {
            let prefix = format!("scripts/{}/{}", s.shard, s.name);
            for e in std::fs::read_dir(&s.dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_file()
                    && p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x, "ts" | "tsx" | "js" | "jsx" | "mjs" | "css"))
                    && let Some(fname) = p.file_name().and_then(|n| n.to_str())
                {
                    files.insert(format!("{prefix}/{fname}"), hash(&read(&p)?));
                }
            }
        }
    }
    let mut m = Manifest {
        app: app.name.clone(),
        database: app.database.name().to_string(),
        cli: env!("CARGO_PKG_VERSION").to_string(),
        build: driver::BUILD.to_string(),
        runtime: report.rt_key.clone(),
        rustc: if !report.rustc_version.is_empty() {
            report.rustc_version.clone()
        } else {
            std::process::Command::new("rustc").arg("-V").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
        },
        binary: keys.get(app.name.as_str()).unwrap_or(&"").to_string(),
        files,
        schema_file: schema_file.clone(),
        migrations: crate::migrate::load(&app.root).into_iter().map(|(name, sql)| (name, hash(sql.as_bytes()))).collect(),
        ..Manifest::default()
    };
    let bytes = read(binary)?;
    (m.binary_sha256, m.binary_bytes) = (hash(&bytes), bytes.len() as u64);
    for s in &app.specs {
        let artifact = keys.get(crate::codegen::shard_crate(&s.shard).as_str()).unwrap_or(&"").to_string();
        m.shards.insert(s.shard.clone(), artifact.clone());
        let script = Script {
            spec: hash(&read(&s.dir.join("spec.toml"))?),
            body: hash(s.body.as_bytes()),
            view: s.view.as_ref().map(|v| hash(v.as_bytes())).unwrap_or_default(),
            artifact,
        };
        m.scripts.insert(s.id.clone(), script);
    }
    // Where the sources are: the commit, and whether the app's files are all in it.
    // Skip spawning `git` when no ancestor directory contains `.git`.
    let has_git = app.root.ancestors().any(|d| d.join(".git").exists());
    if has_git && let Some(commit) = land::git_opt(&app.root, &["rev-parse", "--verify", "HEAD"]) {
        m.git = commit;
        m.path = land::git_opt(&app.root, &["rev-parse", "--show-prefix"]).unwrap_or_default();
        m.clean = land::not_committed(&app.root, &schema_file, app.seed_file.as_deref()).is_ok_and(|loose| loose.is_empty());
    }
    Ok(m)
}

/// Where the manifest of a binary lies: next to it, `<binary>.manifest.toml`.
pub fn beside(binary: &Path) -> PathBuf {
    let mut name = binary.file_name().unwrap_or_default().to_os_string();
    name.push(".manifest.toml");
    binary.with_file_name(name)
}

/// After `kumi build --release`: write the manifest and return its path.
pub fn write(app: &App, report: &driver::Report, binary: &Path) -> Result<PathBuf, String> {
    let path = beside(binary);
    std::fs::write(&path, manifest(app, report, binary)?.to_toml()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

// ---------------------------------------------------------------------------------------
// diff
// ---------------------------------------------------------------------------------------

/// What going from one release to another changes.
#[derive(Default, Debug, PartialEq)]
pub struct Diff {
    /// Script to the parts that differ (`spec`, `body`, `view`).
    pub changed: BTreeMap<String, Vec<&'static str>>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub schema: bool,
    pub migrations_added: Vec<String>,
    pub migrations_changed: Vec<String>,
    pub migrations_removed: Vec<String>,
    /// App-wide files that differ, each with what happened to it.
    pub files: Vec<(String, &'static str)>,
    /// The CLI or the runtime differs, so every shard was compiled again whatever its sources.
    pub toolchain: bool,
    pub shards_rebuilt: Vec<String>,
    pub shards: usize,
}

impl Diff {
    pub fn database_changes(&self) -> bool {
        self.schema || !self.migrations_added.is_empty() || !self.migrations_changed.is_empty() || !self.migrations_removed.is_empty()
    }
    pub fn same(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty() && !self.database_changes() && self.files.is_empty() && !self.toolchain
    }
}

fn sides<'a>(old: &'a BTreeMap<String, String>, new: &'a BTreeMap<String, String>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let added = new.keys().filter(|k| !old.contains_key(*k)).cloned().collect();
    let removed = old.keys().filter(|k| !new.contains_key(*k)).cloned().collect();
    let changed = new.iter().filter(|(k, v)| old.get(*k).is_some_and(|o| o != *v)).map(|(k, _)| k.clone()).collect();
    (added, changed, removed)
}

pub fn diff(old: &Manifest, new: &Manifest) -> Diff {
    let mut d = Diff::default();
    for (id, s) in &new.scripts {
        match old.scripts.get(id) {
            None => d.added.push(id.clone()),
            Some(o) => {
                let parts: Vec<&'static str> = [("spec", &o.spec, &s.spec), ("body", &o.body, &s.body), ("view", &o.view, &s.view)]
                    .into_iter()
                    .filter(|(_, a, b)| a != b)
                    .map(|(n, _, _)| n)
                    .collect();
                if !parts.is_empty() {
                    d.changed.insert(id.clone(), parts);
                }
            }
        }
    }
    d.removed = old.scripts.keys().filter(|id| !new.scripts.contains_key(*id)).cloned().collect();
    let schema = |m: &Manifest| m.files.get(&m.schema_file).cloned().unwrap_or_default();
    d.schema = schema(old) != schema(new);
    (d.migrations_added, d.migrations_changed, d.migrations_removed) = sides(&old.migrations, &new.migrations);
    let (added, changed, removed) = sides(&old.files, &new.files);
    let not_schema = |f: &String| *f != old.schema_file && *f != new.schema_file;
    d.files = added
        .into_iter()
        .map(|f| (f, "added"))
        .chain(changed.into_iter().map(|f| (f, "changed")))
        .chain(removed.into_iter().map(|f| (f, "removed")))
        .filter(|(f, _)| not_schema(f))
        .collect();
    d.files.sort();
    d.toolchain = old.build != new.build || old.runtime != new.runtime || old.rustc != new.rustc;
    d.shards = new.shards.len();
    d.shards_rebuilt = new.shards.iter().filter(|(name, key)| old.shards.get(*name) != Some(*key)).map(|(name, _)| name.clone()).collect();
    d
}

fn print_diff(old: &Manifest, new: &Manifest, d: &Diff, json: bool) {
    if json {
        let list = |v: &[String]| Json::Arr(v.iter().map(|s| Json::Str(s.clone())).collect());
        let obj = Json::Obj(vec![
            ("app".into(), Json::Str(new.app.clone())),
            ("from".into(), Json::Str(old.git.clone())),
            ("to".into(), Json::Str(new.git.clone())),
            ("same".into(), Json::Bool(d.same())),
            (
                "scripts_changed".into(),
                Json::Arr(
                    d.changed
                        .iter()
                        .map(|(id, parts)| {
                            Json::Obj(vec![
                                ("script".into(), Json::Str(id.clone())),
                                ("parts".into(), Json::Arr(parts.iter().map(|p| Json::Str(p.to_string())).collect())),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("scripts_added".into(), list(&d.added)),
            ("scripts_removed".into(), list(&d.removed)),
            ("database_changes".into(), Json::Bool(d.database_changes())),
            ("schema_changed".into(), Json::Bool(d.schema)),
            ("migrations_added".into(), list(&d.migrations_added)),
            ("migrations_changed".into(), list(&d.migrations_changed)),
            ("migrations_removed".into(), list(&d.migrations_removed)),
            (
                "files".into(),
                Json::Arr(
                    d.files
                        .iter()
                        .map(|(f, what)| Json::Obj(vec![("file".into(), Json::Str(f.clone())), ("change".into(), Json::Str(what.to_string()))]))
                        .collect(),
                ),
            ),
            ("toolchain_changed".into(), Json::Bool(d.toolchain)),
            ("shards_rebuilt".into(), list(&d.shards_rebuilt)),
        ]);
        println!("{}", obj.to_text());
        return;
    }
    let at = |m: &Manifest| {
        if m.git.is_empty() {
            "a build outside git".to_string()
        } else {
            format!("{}{}", &m.git[..m.git.len().min(10)], if m.clean { "" } else { " + uncommitted changes" })
        }
    };
    println!("kumi release diff: {} · {} → {}", new.app, at(old), at(new));
    if d.same() {
        println!("  the two releases are the same code, built the same way");
        return;
    }
    let count = |n: usize, what: &str| format!("{n} script{} {what}", if n == 1 { "" } else { "s" });
    if !d.changed.is_empty() {
        let each: Vec<String> = d.changed.iter().map(|(id, parts)| format!("{id} ({})", parts.join(", "))).collect();
        println!("  {}: {}", count(each.len(), "changed"), each.join(", "));
    }
    if !d.added.is_empty() {
        println!("  {}: {}", count(d.added.len(), "added"), d.added.join(", "));
    }
    if !d.removed.is_empty() {
        println!("  {}: {}", count(d.removed.len(), "removed"), d.removed.join(", "));
    }
    if d.changed.is_empty() && d.added.is_empty() && d.removed.is_empty() {
        println!("  no script differs");
    }
    match d.database_changes() {
        false => println!("  database: unchanged (same {}, same migrations)", new.schema_file),
        true => {
            let mut parts = Vec::new();
            if d.schema {
                parts.push(format!("{} changed", new.schema_file));
            }
            for (list, what) in [(&d.migrations_added, "added"), (&d.migrations_changed, "CHANGED"), (&d.migrations_removed, "REMOVED")] {
                if !list.is_empty() {
                    parts.push(format!("{} migration{} {what} ({})", list.len(), if list.len() == 1 { "" } else { "s" }, list.join(", ")));
                }
            }
            println!("  database: CHANGES · {}", parts.join(" · "));
            if d.schema && d.migrations_added.is_empty() && !new.migrations.is_empty() {
                println!("    the schema differs and no migration was added: a start against the old database will be refused");
            }
            if !d.migrations_changed.is_empty() || !d.migrations_removed.is_empty() {
                println!("    a migration a database has applied must not change: the server compares checksums at start and refuses");
            }
        }
    }
    if !d.files.is_empty() {
        println!("  app-wide: {}", d.files.iter().map(|(f, what)| format!("{f} {what}")).collect::<Vec<_>>().join(", "));
    }
    if d.toolchain {
        println!("  built differently: the kumi CLI, the runtime or rustc changed, so every shard was compiled again");
    }
    println!(
        "  shards compiled anew: {} of {}{}",
        d.shards_rebuilt.len(),
        d.shards,
        if d.shards_rebuilt.is_empty() { String::new() } else { format!(" ({})", d.shards_rebuilt.join(", ")) }
    );
}

// ---------------------------------------------------------------------------------------
// rollback
// ---------------------------------------------------------------------------------------

fn refuse(code: &str, what: &str, fix: &str) -> String {
    format!("error[{code}] {what}\n  fix: {fix}")
}

/// The files of one script in a commit, written into `app_dir` in place of what is there.
fn take_script(top: &Path, commit: &str, prefix: &str, id: &str, app_dir: &Path) -> Result<(), String> {
    let folder = format!("scripts/{id}/");
    let tree = land::tree_of(top, commit, &format!("{prefix}{folder}"))?;
    if tree.is_empty() {
        return Err(format!("commit {} has no scripts/{id}", &commit[..commit.len().min(10)]));
    }
    let dir = app_dir.join(&folder);
    let _ = std::fs::remove_dir_all(&dir);
    for (file, blob) in tree {
        let (to, bytes) = (dir.join(&file), land::blob_bytes(top, &blob)?);
        std::fs::create_dir_all(to.parent().unwrap_or(&dir)).and_then(|()| std::fs::write(&to, bytes)).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(())
}

/// Compare the files in `app_dir` with what a manifest says was built. Returns the files that differ.
fn differs(m: &Manifest, app_dir: &Path, only_script: Option<&str>) -> Vec<String> {
    let at = |rel: &str| std::fs::read(app_dir.join(rel)).map(|b| hash(&b)).unwrap_or_default();
    let mut bad = Vec::new();
    for (id, s) in m.scripts.iter().filter(|(id, _)| only_script.is_none_or(|o| o == id.as_str())) {
        for (file, want) in [("spec.toml", &s.spec), ("body.rs", &s.body), ("view.html", &s.view)] {
            let rel = format!("scripts/{id}/{file}");
            if at(&rel) != *want && !(want.is_empty() && !app_dir.join(&rel).exists()) {
                bad.push(rel);
            }
        }
    }
    if only_script.is_none() {
        bad.extend(m.files.iter().filter(|(f, want)| at(f) != **want).map(|(f, _)| f.clone()));
        bad.extend(m.migrations.iter().map(|(f, want)| (format!("migrations/{f}"), want)).filter(|(f, want)| at(f) != **want).map(|(f, _)| f));
    }
    bad
}

pub struct RollbackArgs<'a> {
    pub manifest: &'a Path,
    pub script: &'a str,
    pub to: &'a Path,
    pub json: bool,
}

/// Build the release `manifest` describes with one script as it was in the release `to`
/// describes. Returns the exit code.
fn rollback(root: &Path, a: &RollbackArgs) -> Result<i32, String> {
    let (new, old) = (Manifest::read(a.manifest)?, Manifest::read(a.to)?);
    let id = a.script;
    let short = |c: &str| c[..c.len().min(10)].to_string();
    let Some(was) = old.scripts.get(id) else {
        return Err(refuse(
            "E321",
            &format!("the older release has no script `{id}`, so there is nothing to take it back to"),
            "to take a new script out, remove it and build a release; `kumi release diff` lists what each release holds",
        ));
    };
    let Some(is) = new.scripts.get(id) else {
        return Err(refuse(
            "E321",
            &format!("the release has no script `{id}`"),
            "name a script of the release: `kumi release diff <older> <manifest>` lists the ones that differ",
        ));
    };
    if (&was.spec, &was.body, &was.view) == (&is.spec, &is.body, &is.view) {
        println!("kumi release rollback: `{id}` is the same in both releases; nothing to build");
        return Ok(0);
    }
    for (m, which) in [(&new, "the release"), (&old, "the older release")] {
        if m.git.is_empty() {
            return Err(refuse(
                "E321",
                &format!("{which} was built outside a git repository, so its sources are not on record"),
                "build releases from a commit: the manifest then names it",
            ));
        }
    }
    if !new.clean {
        return Err(refuse(
            "E321",
            &format!("the release was built from commit {} with changes that were not committed, so git does not hold what was built", short(&new.git)),
            "commit, build the release again, and deploy that one: a release built from a clean commit can always be rebuilt",
        ));
    }
    let top = PathBuf::from(land::git(root, &["rev-parse", "--show-toplevel"]).map_err(|_| {
        refuse(
            "E321",
            "this folder is not in a git repository, and the sources of a release are found by its commit",
            "run it in a clone that has both commits",
        )
    })?);
    let common = PathBuf::from(land::git(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
    for m in [&new, &old] {
        if land::git_opt(&top, &["cat-file", "-e", &format!("{}^{{commit}}", m.git)]).is_none() {
            return Err(refuse(
                "E321",
                &format!("commit {} is not in this repository", short(&m.git)),
                "fetch it (`git fetch`), or run the rollback in a clone that has it",
            ));
        }
    }
    // The release as it was built, in a folder of its own: its commit, plus the scripts an
    // earlier rollback had already taken back.
    let home = root.join(".kumi").join("rollback-src");
    let app_dir = land::checkout(&common, &home, &new.git, &new.path)?;
    for (script, commit) in &new.overrides {
        take_script(&top, commit, &new.path, script, &app_dir)?;
    }
    let bad = differs(&new, &app_dir, None);
    if !bad.is_empty() {
        return Err(refuse(
            "E321",
            &format!(
                "commit {} does not hold what the manifest says was built: {} differ{}",
                short(&new.git),
                land::short_list(bad.iter(), 6),
                if bad.len() == 1 { "s" } else { "" }
            ),
            "use the manifest that was written with the binary; a manifest edited by hand, or one of another build, cannot be rebuilt from",
        ));
    }
    // The one script, as the older release had it.
    let from = old.overrides.get(id).unwrap_or(&old.git);
    take_script(&top, from, &old.path, id, &app_dir)?;
    let bad = differs(&old, &app_dir, Some(id));
    if !bad.is_empty() {
        return Err(refuse(
            "E321",
            &format!(
                "commit {} does not hold `{id}` as the older manifest says it was built: {} differ{}",
                short(from),
                land::short_list(bad.iter(), 6),
                if bad.len() == 1 { "s" } else { "" }
            ),
            "the older release was built from files that were not committed, or the manifest is not the one written with it; choose a release built from a clean commit",
        ));
    }
    // It has to pass against the release it goes back into: this schema, these other scripts.
    let no_longer = |what: String| {
        refuse(
            "E320",
            &format!("`{id}` as it was in the older release no longer passes in this one:\n{}", what.trim_end()),
            &format!(
                "the app has moved on under it (the schema, a job it queues, a layout). Fix the script as it is now instead, or take back the release as a whole by deploying the older binary; what changed between the two: kumi release diff {} {}",
                a.to.display(),
                a.manifest.display()
            ),
        )
    };
    let mut d = Diags::default();
    let Some(mut app) = crate::spec::load(&app_dir, &mut d) else {
        return Err(no_longer(d.list.iter().map(|x| format!("  [{}] {}: {}", x.code, x.file, x.msg)).collect::<Vec<_>>().join("\n")));
    };
    if d.ok() {
        crate::sql::check(&mut app, &BTreeSet::new(), &mut d);
    }
    if d.ok() {
        crate::migrate::check(&app, &mut d);
    }
    if d.ok() {
        crate::css::prepare(&mut app);
        crate::islands::prepare(&mut app, &mut d);
    }
    let errors: Vec<String> = d
        .list
        .iter()
        .filter(|x| x.severity == crate::diag::Severity::Error && !x.msg.starts_with("warning"))
        .map(|x| format!("  [{}] {}: {}", x.code, x.file, x.msg))
        .collect();
    if !errors.is_empty() {
        return Err(no_longer(errors.join("\n")));
    }
    let opts = |release: bool| Opts { release, fresh: false, filter: None, skip: BTreeSet::new(), only: None };
    let mut gen_diags = Diags::default();
    let tested = driver::run(&app, Mode::Test, &opts(false), &mut gen_diags);
    crate::pg::sweep_tests();
    let tested = match (tested, gen_diags.ok()) {
        (Ok(r), true) => r,
        (Err(e), _) => return Err(no_longer(e)),
        (_, false) => return Err(no_longer(gen_diags.list.iter().map(|x| format!("  [{}] {}: {}", x.code, x.file, x.msg)).collect::<Vec<_>>().join("\n"))),
    };
    let report = driver::run(&app, Mode::Build, &opts(true), &mut gen_diags).map_err(|e| format!("building the release failed:\n{e}"))?;
    let built = report.binary.clone().ok_or("the build produced no binary")?;
    let mut m = manifest(&app, &report, &built)?;
    (m.git, m.path, m.clean) = (new.git.clone(), new.path.clone(), true);
    m.overrides = new.overrides.clone();
    m.overrides.insert(id.to_string(), from.clone());
    // Out of the working folder, to where a release is looked for.
    let out_dir = root.join(".kumi").join("rollback");
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let binary = out_dir.join(&app.name);
    std::fs::copy(&built, &binary).map_err(|e| format!("{}: {e}", binary.display()))?;
    let manifest_path = beside(&binary);
    std::fs::write(&manifest_path, m.to_toml()).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let delta = diff(&new, &m);
    if a.json {
        let obj = Json::Obj(vec![
            ("script".into(), Json::Str(id.to_string())),
            ("release".into(), Json::Str(new.git.clone())),
            ("taken_from".into(), Json::Str(from.clone())),
            ("binary".into(), Json::Str(binary.display().to_string())),
            ("manifest".into(), Json::Str(manifest_path.display().to_string())),
            ("shards_rebuilt".into(), Json::Arr(delta.shards_rebuilt.iter().map(|s| Json::Str(s.clone())).collect())),
            ("tests_passed".into(), Json::Int(tested.tests_passed as i64)),
        ]);
        println!("{}", obj.to_text());
    } else {
        println!(
            "kumi release rollback: ok · release {} with `{id}` as it was in {} · checks and {} tests passed · {} of {} shards compiled anew ({})",
            short(&new.git),
            short(from),
            tested.tests_passed,
            delta.shards_rebuilt.len(),
            delta.shards,
            delta.shards_rebuilt.join(", ")
        );
        println!("{}", binary.display());
        println!("{}", manifest_path.display());
    }
    Ok(0)
}

const USAGE: &str = "usage: kumi release diff <old manifest> <new manifest>
       kumi release rollback <manifest> --script <shard>/<name> --to <older manifest>
a manifest is written next to the binary by `kumi build --release`: .kumi/release/<app>.manifest.toml";

/// `kumi release ...`
pub fn command(root: Option<&Path>, args: &[String], script: Option<&str>, to: Option<&str>, json: bool) -> i32 {
    let arg = |i: usize| args.get(i).map(String::as_str);
    let done = match (arg(0), arg(1), arg(2), script, to) {
        (Some("diff"), Some(old), Some(new), None, None) => {
            Manifest::read(Path::new(old)).and_then(|o| Ok((o, Manifest::read(Path::new(new))?))).map(|(o, n)| {
                print_diff(&o, &n, &diff(&o, &n), json);
                0
            })
        }
        (Some("rollback"), Some(manifest), None, Some(script), Some(to)) => match root {
            Some(root) => rollback(root, &RollbackArgs { manifest: Path::new(manifest), script, to: Path::new(to), json }),
            None => Err("no kumi.toml here or in any folder above: run the rollback in the app's folder, in a clone of its repository".into()),
        },
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    done.unwrap_or_else(|e| {
        eprintln!("kumi release: {e}");
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Manifest {
        let script =
            |n: &str, view: &str| Script { spec: format!("spec-{n}"), body: format!("body-{n}"), view: view.to_string(), artifact: "art-notes".into() };
        Manifest {
            app: "notes".into(),
            database: "sqlite".into(),
            cli: "0.0.1".into(),
            build: "b1".into(),
            runtime: "rt1".into(),
            rustc: "rustc 1.98.0".into(),
            binary: "bin1".into(),
            binary_sha256: "aa".into(),
            binary_bytes: 5,
            schema_file: "schema.sql".into(),
            files: BTreeMap::from([("kumi.toml".into(), "c1".into()), ("schema.sql".into(), "s1".into()), ("layouts/main.html".into(), "l1".into())]),
            migrations: BTreeMap::from([("0001_init.sql".into(), "m1".into())]),
            shards: BTreeMap::from([("notes".into(), "art-notes".into()), ("admin".into(), "art-admin".into())]),
            scripts: BTreeMap::from([
                ("notes/add".into(), script("add", "")),
                ("notes/list".into(), script("list", "view-list")),
                ("admin/purge".into(), script("purge", "")),
            ]),
            git: "0123456789abcdef".into(),
            path: "apps/notes/".into(),
            clean: true,
            overrides: BTreeMap::new(),
        }
    }

    #[test]
    fn a_manifest_reads_back_as_it_was_written() {
        let mut m = sample();
        m.overrides.insert("notes/add".into(), "fedcba".into());
        let text = m.to_toml();
        assert_eq!(Manifest::parse(&text).unwrap(), m, "{text}");
        assert!(text.contains("[scripts.\"notes/list\"]") && text.contains("view = \"view-list\"") && text.contains("clean = true"), "{text}");
        // A build outside git has no source, and says so by leaving it out.
        let outside = Manifest { git: String::new(), path: String::new(), clean: false, ..sample() };
        assert!(!outside.to_toml().contains("[source]"));
        assert_eq!(Manifest::parse(&outside.to_toml()).unwrap(), outside);
        assert!(Manifest::parse("name = \"x\"\n").unwrap_err().contains("not a release manifest"));
    }

    #[test]
    fn a_diff_says_which_scripts_and_whether_the_database() {
        let old = sample();
        assert!(diff(&old, &old).same());
        let mut new = sample();
        new.scripts.get_mut("notes/list").unwrap().body = "body-list-2".into();
        new.scripts.get_mut("notes/list").unwrap().view = "view-2".into();
        new.scripts.remove("admin/purge");
        new.shards.remove("admin");
        new.scripts.insert("notes/tag".into(), Script { spec: "s".into(), body: "b".into(), view: String::new(), artifact: "art-notes-2".into() });
        new.shards.insert("notes".into(), "art-notes-2".into());
        let d = diff(&old, &new);
        assert_eq!(d.changed, BTreeMap::from([("notes/list".to_string(), vec!["body", "view"])]));
        assert_eq!((d.added.clone(), d.removed.clone()), (vec!["notes/tag".to_string()], vec!["admin/purge".to_string()]));
        assert!(!d.database_changes() && !d.toolchain && d.files.is_empty() && !d.same());
        assert_eq!(d.shards_rebuilt, ["notes"]);
        // The schema, a new migration, a layout: the database changes, and it is said apart from the scripts.
        new.files.insert("schema.sql".into(), "s2".into());
        new.files.insert("layouts/main.html".into(), "l2".into());
        new.files.insert("static/app.css".into(), "x".into());
        new.migrations.insert("0002_tags.sql".into(), "m2".into());
        new.runtime = "rt2".into();
        let d = diff(&old, &new);
        assert!(d.schema && d.database_changes() && d.toolchain);
        assert_eq!(d.migrations_added, ["0002_tags.sql"]);
        assert_eq!(d.files, [("layouts/main.html".to_string(), "changed"), ("static/app.css".to_string(), "added")]);
        // A migration that changed is its own kind of news.
        new.migrations.insert("0001_init.sql".into(), "other".into());
        assert_eq!(diff(&old, &new).migrations_changed, ["0001_init.sql"]);
    }
}
