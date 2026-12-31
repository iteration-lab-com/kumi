//! Components: ready-made modules that `kumi add <name>` copies into an app as ordinary
//! code the app then owns. Nothing of a component is a dependency of the built app, and
//! nothing is fetched: the first-party ones are carried in this binary (`build.rs`), and any
//! other is a folder (`--from`).
//!
//! A component is a folder with a manifest (`component.toml`), a `README.md` for the agent
//! that adopts it, scripts, statements for the schema and seed files, partials and static
//! files, and optionally the same paths again under `postgres/` for an app on PostgreSQL.
//! What it can reach (hosts, secrets, tables, mail, jobs) is not said in the manifest: it is
//! read from its scripts' specs, which are what the checker and the runtime enforce.
//!
//! `add` decides everything before it writes anything, verifies the app with the component
//! in a copy (`.kumi/add/app`, with the functions `kumi land` proves a merged tree with),
//! and only then writes: the files, the schema and seed statements (merged statement by
//! statement, again `land`'s), a migration numbered after the app's last, the component's
//! folder as it was (`components/<name>/`: the base a later update merges from) and the lock
//! (`components.lock`: version, origin, a hash per copied file).
use crate::diag::{Diag, Diags};
use crate::land::{self, Stopped};
use crate::spec::{Database, is_ident};
use kumi_rt::json::Json;
use kumi_rt::sha;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;
use toml::{Table, Value};

// COMPONENTS: every first-party component, as (name, [(path inside its folder, bytes)]).
include!(concat!(env!("OUT_DIR"), "/components.rs"));

/// The lock file, next to `kumi.toml`.
pub const LOCK: &str = "components.lock";
/// The folder of an app that holds each added component as it was when it was copied.
pub const REFERENCE: &str = "components";

/// Static files an app may hold (`spec::load` refuses others).
const STATIC_TYPES: &[&str] = &["css", "js", "svg", "png", "ico", "txt", "woff2"];

type Files = BTreeMap<String, Vec<u8>>;

fn hash(bytes: &[u8]) -> String {
    sha::hex(&sha::sha256(bytes))
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The first control character of a text (a line break, an escape), as it is written in
/// source. What a component says about itself is printed on the screen that says what it can
/// reach: with an escape sequence it could move the cursor and write over those lines.
fn control(text: &str) -> Option<String> {
    text.chars().find(|c| c.is_control()).map(|c| c.escape_default().to_string())
}

/// A component's name: a lower-case word, with hyphens inside it.
pub fn name_ok(name: &str) -> bool {
    name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

// ---------------------------------------------------------------------------------------
// A component as it is on disk
// ---------------------------------------------------------------------------------------

/// `component.toml`.
#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub name: String,
    /// A whole number that only grows.
    pub version: u32,
    pub summary: String,
    /// The format of app files its scripts are written in.
    pub format: u32,
    pub databases: Vec<String>,
    /// The layout its pages name: the one thing `add` may replace.
    pub layout: Option<String>,
    /// Every secret its scripts name, with what the adopter must put there.
    pub settings: BTreeMap<String, String>,
    /// Tables of the app it needs, with the columns and their types.
    pub expects: BTreeMap<String, BTreeMap<String, String>>,
    /// What the adopter must do after adding, besides the settings.
    pub next: Vec<String>,
    /// What the adopter names at copy time (`--set name=value`): name to kind (`table`,
    /// `column`, `text`) and what it is for. Each `__name__` in the component's files and
    /// paths is replaced by the value.
    pub parameters: BTreeMap<String, (String, String)>,
    /// The pages it brings that people get to by a link: what `kumi add` tells the adopter
    /// to link to, in one wording for every component, and only while the app does not.
    pub links: Vec<Link>,
    /// Lines of `kumi.toml` it needs: `(key, the lines, why)`. Told while the app's
    /// `kumi.toml` has no such key.
    pub kumi_toml: Vec<(String, String, String)>,
}

/// A page of a component that the app should lead to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub href: String,
    pub label: String,
    /// The role the page is for, when it is not for every signed-in user.
    pub role: Option<String>,
    /// It is reached by a form that posts there (a sign-out button), not by a link.
    pub form: bool,
    /// It is for someone who is not signed in (a sign-in page): `for = "signed-out"`. Every
    /// other link is for a signed-in caller.
    pub signed_out: bool,
}

/// The address a body's `SITE` holds until its adopter sets it.
const SITE_AS_COPIED: &str = "const SITE: &str = \"http://127.0.0.1:8080\";";

/// What is left to do after a component is in an app, in one wording for every component.
/// Each part is told only while it is still to do: a link the app's pages do not have, a key
/// its `kumi.toml` lacks, a `SITE` that is still the address a development server has.
#[derive(Default)]
pub struct Steps {
    /// `(secret, what to put there)`.
    pub secrets: Vec<(String, String)>,
    pub kumi_toml: Vec<(String, String, String)>,
    /// The files whose `SITE` is as copied.
    pub site: Vec<String>,
    pub links: Vec<Link>,
    /// The component's own steps, as its manifest words them.
    pub own: Vec<String>,
}

impl Steps {
    /// The steps of one component, as `kumi add` lists them.
    pub fn lines(&self, name: &str) -> Vec<String> {
        let mut v: Vec<String> = self.secrets.iter().map(|(k, what)| format!("set {k} in the server's environment: {what}")).collect();
        v.extend(self.kumi_toml.iter().map(|(_, lines, why)| format!("add to kumi.toml, {why}:\n       {}", lines.trim().replace('\n', "\n       "))));
        v.extend(site_step(&self.site));
        v.extend(links_step(&self.links));
        v.extend(self.own.iter().cloned());
        v.push(format!("read {REFERENCE}/{name}/README.md: what the component does, and what is safe to change (its files are yours now)"));
        v
    }
}

/// "Set SITE", said once for however many files hold it.
pub fn site_step(files: &[String]) -> Option<String> {
    (!files.is_empty()).then(|| {
        format!("set SITE (your app's address) at the top of {}: links in mail, and addresses given to other services, start with it", files.join(", "))
    })
}

/// "Link to", said once for however many pages there are.
pub fn links_step(links: &[Link]) -> Option<String> {
    let one = |l: &Link| match (&l.role, l.form, l.signed_out) {
        (_, true, _) => format!("{} ({}: a form that posts there, shown to someone signed in)", l.href, l.label),
        (Some(role), _, _) => format!("{} ({}, for role `{role}`)", l.href, l.label),
        (None, _, true) => format!("{} ({}, shown to someone who is not signed in)", l.href, l.label),
        (None, _, false) => format!("{} ({})", l.href, l.label),
    };
    (!links.is_empty())
        .then(|| format!("link to it from your layout, or from the page it belongs on: {}", links.iter().map(one).collect::<Vec<_>>().join(", ")))
}

/// Every `.html` file of an app's layouts, partials and views, but for the paths in `but`.
fn pages_of(root: &Path, but: &BTreeSet<String>) -> String {
    fn walk(at: &Path, rel: &str, but: &BTreeSet<String>, out: &mut String) {
        let Ok(entries) = std::fs::read_dir(at) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&e.path(), &path, but, out);
            } else if name.ends_with(".html") && !but.contains(&path) {
                out.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
            }
        }
    }
    let mut out = String::new();
    for folder in ["layouts", "partials", "scripts"] {
        walk(&root.join(folder), folder, but, &mut out);
    }
    out
}

/// What is left to do for a component whose files (as they are, or would be, in the app)
/// are `files`: `expand` fills the component's parameters into a link's address.
pub fn steps_for(m: &Manifest, files: &BTreeMap<String, Vec<u8>>, expand: &dyn Fn(&str) -> String, root: &Path) -> Steps {
    let own: BTreeSet<String> = files.keys().cloned().collect();
    let pages = pages_of(root, &own);
    let toml: Table = std::fs::read_to_string(root.join("kumi.toml")).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
    Steps {
        secrets: m.settings.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        kumi_toml: m.kumi_toml.iter().filter(|(key, _, _)| !toml.contains_key(key)).cloned().collect(),
        site: files.iter().filter(|(_, bytes)| String::from_utf8_lossy(bytes).contains(SITE_AS_COPIED)).map(|(p, _)| p.clone()).collect(),
        links: m.links.iter().map(|l| Link { href: expand(&l.href), ..l.clone() }).filter(|l| !pages.contains(&format!("\"{}\"", l.href))).collect(),
        own: m.next.clone(),
    }
}

/// The same for a component that is in the app: by what the lock recorded of it.
pub fn steps_in_app(root: &Path, name: &str) -> Option<(Manifest, Steps)> {
    let entry = read_lock(root).ok()?.remove(name)?;
    let m = first_party(entry.component.as_deref().unwrap_or(name)).and_then(|files| manifest_of(&files, &mut Diags::default()))?;
    let files: BTreeMap<String, Vec<u8>> = entry.files.keys().filter_map(|p| Some((p.clone(), std::fs::read(root.join(p)).ok()?))).collect();
    let steps = steps_for(&m, &files, &|text| entry.params.expand(text), root);
    Some((m, steps))
}

pub struct Component {
    pub manifest: Manifest,
    /// Every file of the folder, by its path inside it.
    pub files: Files,
    /// `kumi` for the first-party set in this binary, `path` for a folder, `git` for a
    /// repository that was fetched.
    pub source: &'static str,
    /// For `git`: where it came from, and the commit that was read.
    pub origin: Option<Origin>,
}

/// Where a component from a git repository came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origin {
    /// The address, without a user name or password in it.
    pub url: String,
    /// The branch, tag or commit that was asked for (`#ref`), when one was.
    pub reference: Option<String>,
    /// The commit that was read.
    pub commit: String,
}

/// `--from` names a git repository when it is an address: `https://…`, `ssh://…`,
/// `git@host:path` or `file://…`, each optionally followed by `#<branch, tag or commit>`.
pub fn git_address(from: &str) -> Option<(&str, Option<&str>)> {
    let (url, reference) = match from.split_once('#') {
        Some((url, reference)) => (url, Some(reference)),
        None => (from, None),
    };
    (url.starts_with("https://") || url.starts_with("ssh://") || url.starts_with("file://") || (url.starts_with("git@") && url.contains(':')))
        .then_some((url, reference))
}

/// What may be handed to git as an address and a ref: nothing it could take for an option,
/// and nothing with a space or a control character in it.
fn fetchable(url: &str, reference: Option<&str>) -> Result<(), String> {
    if let Some(r) = reference
        && (r.is_empty() || r.len() > 200 || r.starts_with('-') || !r.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c)))
    {
        return Err(format!("`{r}` cannot name a branch, a tag or a commit"));
    }
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    if url.len() > 2000 || url.starts_with('-') || host.starts_with('-') || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("the address holds a space, or a part of it starts with a dash".to_string());
    }
    Ok(())
}

/// An address as it is shown and recorded: without the user name and password some carry.
fn without_credentials(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) if scheme != "ssh" => {
            let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
            let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            format!("{scheme}://{host}{}{path}", if rest.contains('/') { "/" } else { "" })
        }
        _ => url.to_string(),
    }
}

/// The most one file of a fetched repository may hold: a component is some kilobytes of text.
const FETCH_MOST_BYTES: u64 = 64 << 20;

/// Fetch one commit of a repository into a new folder in the temp folder, with nothing of
/// the repository able to act on this machine: no hooks, no other transports, symbolic
/// links written out as text. Returns the folder (the caller removes it) and the commit.
fn fetch(url: &str, reference: Option<&str>) -> Result<(PathBuf, String), String> {
    fetchable(url, reference)?;
    let dir = std::env::temp_dir().join(format!("kumi-component-{}-{:x}", std::process::id(), kumi_rt::run::fresh_seed()));
    let git = |args: &[&str]| -> Result<String, String> {
        // No file git writes may grow past the limit: a repository that is not a component
        // but a way to fill the disk ends the fetch instead (`ulimit -f` counts 512 bytes).
        let out = std::process::Command::new("sh")
            .args(["-c", &format!("ulimit -f {} 2>/dev/null; exec git \"$@\"", FETCH_MOST_BYTES / 512), "git"])
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.symlinks=false",
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "protocol.fd.allow=never",
                "-c",
                "advice.detachedHead=false",
            ])
            .arg("-C")
            .arg(&dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("cannot run git: {e}"))?;
        match out.status.success() {
            true => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
            false => Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("git failed").trim().to_string()),
        }
    };
    // The folder is this user's alone while it is there: a private component is private code,
    // and the temp folder is everybody's.
    {
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let fetched = git(&["init", "-q"])
        .and_then(|_| git(&["fetch", "-q", "--depth", "1", "--no-tags", url, reference.unwrap_or("HEAD")]))
        .and_then(|_| git(&["checkout", "-q", "FETCH_HEAD"]))
        .and_then(|_| git(&["rev-parse", "HEAD"]));
    match fetched {
        Ok(commit) => Ok((dir, commit)),
        Err(why) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(why)
        }
    }
}

const MANIFEST_FORM: &str = "a manifest holds name, version (a whole number), summary, format, databases = [\"sqlite\"] and optionally layout, next = [..], [settings] and [expects.<table>]: links = [{ href, label }] and [[kumi_toml]]: `kumi docs components`";

fn manifest_of(files: &Files, d: &mut Diags) -> Option<Manifest> {
    let file = "component.toml";
    let Some(bytes) = files.get(file) else {
        d.fix("E050", file, "the folder has no component.toml, so it is not a component", MANIFEST_FORM);
        return None;
    };
    let t = match String::from_utf8_lossy(bytes).parse::<Table>() {
        Ok(t) => t,
        Err(e) => {
            d.fix("E050", file, format!("not valid TOML: {}", e.to_string().trim().replace('\n', " | ")), MANIFEST_FORM);
            return None;
        }
    };
    let before = d.list.len();
    let allowed = ["name", "version", "summary", "format", "databases", "layout", "next", "settings", "expects", "parameters", "links", "kumi_toml"];
    for k in t.keys().filter(|k| !allowed.contains(&k.as_str())) {
        d.fix("E050", file, format!("unknown key `{k}`"), MANIFEST_FORM);
    }
    let text = |k: &str, d: &mut Diags| match t.get(k) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(_) => {
            d.fix("E050", file, format!("`{k}` must be text"), MANIFEST_FORM);
            None
        }
        None => None,
    };
    let number = |k: &str, d: &mut Diags| match t.get(k) {
        Some(Value::Integer(n)) if (1..=i64::from(u32::MAX)).contains(n) => *n as u32,
        _ => {
            d.fix("E050", file, format!("`{k}` must be a whole number from 1"), MANIFEST_FORM);
            0
        }
    };
    let list = |k: &str, d: &mut Diags| match t.get(k) {
        None => Vec::new(),
        Some(Value::Array(a)) if a.iter().all(|v| v.is_str()) => a.iter().filter_map(|v| v.as_str()).map(str::to_string).collect(),
        Some(_) => {
            d.fix("E050", file, format!("`{k}` must be a list of texts"), MANIFEST_FORM);
            Vec::new()
        }
    };
    let mut m = Manifest {
        name: text("name", d).unwrap_or_default(),
        version: number("version", d),
        summary: text("summary", d).unwrap_or_default(),
        format: number("format", d),
        databases: list("databases", d),
        layout: text("layout", d),
        next: list("next", d),
        ..Default::default()
    };
    if !name_ok(&m.name) {
        d.fix(
            "E050",
            file,
            format!("`{}` cannot name a component", m.name),
            "name is lower-case letters, digits and hyphens, starting with a letter: name = \"api-keys\"",
        );
    }
    if m.summary.is_empty() {
        d.fix("E050", file, "missing `summary`", "say in one line what the component gives an app: summary = \"...\"");
    }
    if m.databases.is_empty() || m.databases.iter().any(|x| x != "sqlite" && x != "postgres") {
        d.fix(
            "E050",
            file,
            "`databases` must name the databases the component has files for",
            "databases = [\"sqlite\"], or [\"sqlite\", \"postgres\"] with the PostgreSQL files under postgres/",
        );
    }
    match t.get("settings") {
        None => {}
        Some(Value::Table(s)) if s.values().all(|v| v.as_str().is_some_and(|x| !x.trim().is_empty())) => {
            m.settings = s.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect();
        }
        Some(_) => d.fix("E050", file, "[settings] must hold one line per secret: NAME = \"what to put there\"", MANIFEST_FORM),
    }
    match t.get("parameters") {
        None => {}
        Some(Value::Table(ps)) => {
            for (key, v) in ps {
                let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("text");
                let about = v.get("about").and_then(|k| k.as_str()).unwrap_or("");
                if !is_ident(key) || !PARAMETER_KINDS.contains(&kind) || about.trim().is_empty() || !v.is_table() {
                    d.fix(
                        "E050",
                        file,
                        format!("[parameters.{key}] cannot be read"),
                        "a parameter is a lower-case name with kind = \"table\" (a table of the app), \"column\" (a text column of that table), \"word\" (a lower-case word: the only other kind a file's name may hold) or \"text\" (a line of plain text, for the contents of files only), and about = \"what the adopter names here\"",
                    );
                } else {
                    m.parameters.insert(key.clone(), (kind.to_string(), about.to_string()));
                }
            }
        }
        Some(_) => d.fix("E050", file, "`parameters` must be tables: [parameters.<name>]", MANIFEST_FORM),
    }
    match t.get("expects") {
        None => {}
        Some(Value::Table(e)) => {
            for (table, cols) in e {
                match cols {
                    Value::Table(c) if c.values().all(|v| matches!(v.as_str(), Some("int" | "text" | "bool" | "any"))) => {
                        m.expects.insert(
                            table.to_ascii_lowercase(),
                            c.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.as_str().unwrap_or("").to_string())).collect(),
                        );
                    }
                    _ => d.fix(
                        "E050",
                        file,
                        format!("[expects.{table}] must hold the columns the component needs, each with a type"),
                        "write for example [expects.users] and under it id = \"int\"; the types are \"int\", \"text\", \"bool\" and \"any\"",
                    ),
                }
            }
        }
        Some(_) => d.fix("E050", file, "`expects` must be tables: [expects.<table of the app>]", MANIFEST_FORM),
    }
    // The pages to link to, and the lines of kumi.toml it needs.
    let tables = |k: &str, d: &mut Diags| match t.get(k) {
        None => Vec::new(),
        Some(Value::Array(a)) if a.iter().all(|v| v.is_table()) => a.iter().filter_map(|v| v.as_table()).cloned().collect(),
        Some(_) => {
            d.fix("E050", file, format!("`{k}` must be a list of tables"), MANIFEST_FORM);
            Vec::new()
        }
    };
    for l in tables("links", d) {
        let get = |k: &str| l.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let link = Link {
            href: get("href"),
            label: get("label"),
            role: l.get("role").and_then(|v| v.as_str()).map(str::to_string),
            form: l.get("form").and_then(|v| v.as_bool()).unwrap_or(false),
            signed_out: l.get("for").and_then(|v| v.as_str()) == Some("signed-out"),
        };
        let whom = l.get("for").is_none_or(|v| matches!(v.as_str(), Some("signed-in" | "signed-out")));
        let plain = |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_control() || c == '"' || c == '<');
        if !link.href.starts_with('/')
            || !plain(&link.href)
            || link.href.contains(' ')
            || !plain(&link.label)
            || link.role.as_deref().is_some_and(|r| !plain(r))
            || !whom
            || (link.signed_out && (link.role.is_some() || link.form))
        {
            d.fix("E050", file, "an entry of `links` cannot be read", "write links = [{ href = \"/teams\", label = \"Teams\" }]: a path of the app and what to call it, with role = \"admin\" for a page of one role, form = true for an address a form posts to, and for = \"signed-out\" for a page of someone who is not signed in (a sign-in page; every other link is for = \"signed-in\")");
        } else {
            m.links.push(link);
        }
    }
    for e in tables("kumi_toml", d) {
        let get = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let (key, lines, why) = (get("key"), get("lines"), get("why"));
        let readable = lines.parse::<Table>().is_ok_and(|t| t.len() == 1 && t.contains_key(&key));
        if !is_ident(&key) || !readable || why.is_empty() || why.chars().any(|c| c.is_control()) || lines.chars().any(|c| c.is_control() && c != '\n') {
            d.fix("E050", file, "an entry of `kumi_toml` cannot be read", "write [[kumi_toml]] with key = \"login\", lines = 'login = \"/login\"' (TOML that sets that one key, as it goes into kumi.toml) and why = \"so that ...\"");
        } else {
            m.kumi_toml.push((key, lines, why));
        }
    }
    let said = [("summary", &m.summary)].into_iter().chain(m.layout.iter().map(|l| ("layout", l))).chain(m.next.iter().map(|n| ("next", n)));
    let said = said.chain(m.settings.iter().flat_map(|(k, v)| [("[settings]", k), ("[settings]", v)]));
    let said = said.chain(m.expects.iter().flat_map(|(t, cols)| std::iter::once(("[expects]", t)).chain(cols.keys().map(|c| ("[expects]", c)))));
    let bad: Vec<(&str, String)> = said.filter_map(|(k, text)| control(text).map(|c| (k, c))).collect();
    for (k, c) in bad {
        d.fix(
            "E050",
            file,
            format!("`{k}` holds the control character `{c}`"),
            "a manifest's texts are one line each, of printable characters: they are shown on the screen that says what the component can reach",
        );
    }
    if m.format > crate::upgrade::FORMAT {
        d.fix(
            "E050",
            file,
            format!("the component is written in format {}, and this kumi reads format {}", m.format, crate::upgrade::FORMAT),
            "install a newer kumi (`kumi version` prints the format it reads), or take an older version of the component",
        );
    } else if m.format != 0 && m.format < crate::upgrade::FORMAT {
        d.fix(
            "E050",
            file,
            format!("the component is written in format {}, an older one than this app's ({})", m.format, crate::upgrade::FORMAT),
            "take a newer version of the component; its author brings it up with `kumi upgrade` in an app that holds it",
        );
    }
    (d.list.len() == before).then_some(m)
}

/// The first-party components in this binary, by name.
fn first_party(name: &str) -> Option<Files> {
    COMPONENTS.iter().find(|(n, _)| *n == name).map(|(_, files)| files.iter().map(|(p, b)| (p.to_string(), b.to_vec())).collect())
}

/// Every file under a folder, by its path inside it. Hidden files and folders are left out.
///
/// A component is files and folders and nothing else. A link is not followed, wherever it
/// points: followed, `static/notes.txt -> ~/.ssh/id_ed25519` in a folder someone else made
/// would copy that file into the app's `static/`, which the app serves to everyone.
fn folder(dir: &Path) -> Result<Files, String> {
    fn walk(at: &Path, rel: &str, out: &mut Files) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(at).map_err(|e| format!("{}: {e}", at.display()))?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            // The entry's own kind, not that of what a link leads to.
            let kind = e.file_type().map_err(|e2| format!("{}: {e2}", e.path().display()))?;
            if kind.is_symlink() {
                return Err(format!(
                    "{path} is a link, and a component is made of files and folders only: a link is not followed, because it can lead out of the component's folder"
                ));
            } else if kind.is_dir() {
                walk(&e.path(), &path, out)?;
            } else if kind.is_file() {
                out.insert(path, std::fs::read(e.path()).map_err(|e2| format!("{}: {e2}", e.path().display()))?);
            } else {
                return Err(format!("{path} is neither a file nor a folder"));
            }
        }
        Ok(())
    }
    let mut out = Files::new();
    walk(dir, "", &mut out)?;
    Ok(out)
}

/// The component called `name`: from `from` (the component's own folder, or a folder that
/// holds one of that name), or from the first-party set.
pub fn find(name: &str, from: Option<&Path>, d: &mut Diags) -> Option<Component> {
    if !name_ok(name) {
        d.fix(
            "E050",
            name,
            format!("`{name}` cannot name a component"),
            "a component's name is lower-case letters, digits and hyphens; `kumi components` lists the ones this kumi has",
        );
        return None;
    }
    let mut origin = None;
    let (files, source) = match from {
        Some(given) => {
            // An address: one commit of the repository is fetched, read, and removed again.
            let asked = given.to_string_lossy().to_string();
            let fetched = match git_address(&asked) {
                Some((url, reference)) => match fetch(url, reference) {
                    Ok((dir, commit)) => {
                        origin = Some(Origin { url: without_credentials(url), reference: reference.map(str::to_string), commit });
                        Some(dir)
                    }
                    Err(why) => {
                        d.fix(
                            "E050",
                            &without_credentials(url),
                            format!("the repository could not be fetched: {why}"),
                            "--from takes https://…, ssh://…, git@host:path or file://…, optionally followed by #<branch, tag or commit>; `git ls-remote <address>` says whether it can be reached from here",
                        );
                        return None;
                    }
                },
                None => None,
            };
            let dir = fetched.as_deref().unwrap_or(given);
            let shown = origin.as_ref().map_or_else(|| dir.display().to_string(), |o| o.url.clone());
            let at = [dir.to_path_buf(), dir.join(name), dir.join("components").join(name)].into_iter().find(|p| p.join("component.toml").exists());
            let read = match &at {
                Some(at) => folder(at).map_err(|e| format!("cannot read the component: {e}")),
                None => Err(format!("no component `{name}` there: none of component.toml, {name}/component.toml and components/{name}/component.toml exists")),
            };
            if let Some(dir) = &fetched {
                let _ = std::fs::remove_dir_all(dir);
            }
            match read {
                Ok(f) => (f, if origin.is_some() { "git" } else { "path" }),
                Err(e) => {
                    d.fix("E050", &shown, e, "--from names the component's own folder, a folder that holds one folder per component (also under components/), or a git repository laid out so; its files must be readable, with a copy of the file where a link is");
                    return None;
                }
            }
        }
        None => match first_party(name) {
            Some(f) => (f, "kumi"),
            None => {
                let known: Vec<&str> = COMPONENTS.iter().map(|(n, _)| *n).collect();
                let hint = match crate::diag::nearest(name, &known) {
                    Some(n) => format!("did you mean `{n}`? "),
                    None => String::new(),
                };
                d.fix(
                    "E050",
                    name,
                    format!("this kumi has no component `{name}`"),
                    format!(
                        "{hint}`kumi components` lists them ({}); a component in a folder of your own is added with `kumi add {name} --from <folder>`",
                        if known.is_empty() { "none".to_string() } else { known.join(", ") }
                    ),
                );
                return None;
            }
        },
    };
    let manifest = manifest_of(&files, d)?;
    if manifest.name != name {
        d.fix(
            "E050",
            "component.toml",
            format!("the folder holds the component `{}`, not `{name}`", manifest.name),
            format!("add it under its own name: `kumi add {}`", manifest.name),
        );
        return None;
    }
    Some(Component { manifest, files, source, origin })
}

// ---------------------------------------------------------------------------------------
// A component as one app gets it
// ---------------------------------------------------------------------------------------

/// What a component comes to for one app: the files by where they go, and the statements.
#[derive(Default, Clone)]
pub struct Resolved {
    /// `scripts/…`, `partials/…`, `static/…`: path in the app to bytes.
    pub files: Files,
    pub schema: String,
    pub seed: String,
    /// `migrations/<version>.sql`: the hand-written step that leads to that version.
    pub steps: BTreeMap<u32, String>,
}

impl Resolved {
    /// The scripts it holds, as `shard/name`.
    pub fn scripts(&self) -> BTreeSet<String> {
        self.files.keys().filter_map(|p| script_of(p)).map(|(id, _)| id).collect()
    }
    /// What the lock records: every file as copied, and the two statement files.
    pub fn hashes(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = self.files.iter().map(|(p, b)| (p.clone(), hash(b))).collect();
        for (name, text) in [("schema.sql", &self.schema), ("seed.sql", &self.seed)] {
            if !text.trim().is_empty() {
                out.insert(name.to_string(), hash(text.as_bytes()));
            }
        }
        out
    }
}

/// `scripts/<shard>/<name>/<file>`: the script's id and the file inside its folder.
fn script_of(path: &str) -> Option<(String, &str)> {
    let rest = path.strip_prefix("scripts/")?;
    let (shard, rest) = rest.split_once('/')?;
    let (name, file) = rest.split_once('/')?;
    (!file.is_empty()).then(|| (format!("{shard}/{name}"), file))
}

/// Whether `path` is one a component may copy into an app: a script's three files, a
/// partial, a static file. (Its statements and its own two files are named apart.)
/// The kinds a parameter can be. `table`, `column` and `word` are lower-case words and may
/// stand in a file's name; `text` is a line of plain text and may stand in contents only.
const PARAMETER_KINDS: [&str; 4] = ["table", "column", "word", "text"];

/// Whether a value can be what its parameter's kind says. A value is written into paths,
/// specs, SQL, bodies and views exactly as it is, so it may hold nothing that ends a name,
/// a string, a statement or a tag in any of them, and nothing that reads as a path.
fn value_ok(kind: &str, value: &str) -> Result<(), &'static str> {
    match kind {
        "text" => {
            let plain = |c: char| c.is_alphanumeric() || c == ' ' || "-.,:!?()+@#".contains(c);
            match !value.is_empty() && value.chars().count() <= 200 && value.chars().all(plain) && value.trim() == value && !value.contains("__") {
                true => Ok(()),
                false => Err("a text value is one line of at most 200 letters, digits, spaces and - . , : ! ? ( ) + @ #, without a space at either end"),
            }
        }
        _ => match is_ident(value) && value.len() <= 63 && !value.contains("__") {
            true => Ok(()),
            false => Err("the value is a lower-case word: letters, digits and single underscores, starting with a letter, at most 63 characters"),
        },
    }
}

/// After the parameters are filled in: every file is again one a component may bring, at a
/// path inside the app. The values are held to their kinds before this; this is the second
/// lock on the same door, and it holds whatever a kind may come to allow.
fn filled_paths_ok(r: &Resolved, d: &mut Diags) {
    for path in r.files.keys().filter(|p| !may_bring(p)) {
        d.fix(
            "E058",
            path,
            "with its parameters filled in, the component would write a file a component may not bring",
            "a parameter in a file's name is a lower-case word (kind = \"table\", \"column\" or \"word\"); name one, and nothing with a dot, a slash or a space",
        );
    }
}

fn may_bring(path: &str) -> bool {
    match path.split('/').collect::<Vec<_>>().as_slice() {
        ["scripts", shard, name, file] => is_ident(shard) && is_ident(name) && ["spec.toml", "body.rs", "view.html"].contains(file),
        ["partials", file] => file.strip_suffix(".html").is_some_and(is_ident),
        ["static", file] => file.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && STATIC_TYPES.contains(&ext)),
        _ => false,
    }
}

/// The component's files for an app on `db`, with its pages' layout replaced by `layout`.
/// Anything a component may not bring is `E050` against the file.
pub fn resolve(c: &Component, db: Database, layout: Option<&str>, d: &mut Diags) -> Resolved {
    let mut r = Resolved::default();
    // The files for this database: the folder's own, and over them the ones under postgres/.
    let mut effective: BTreeMap<&str, &Vec<u8>> = c.files.iter().filter(|(p, _)| !p.starts_with("postgres/")).map(|(p, b)| (p.as_str(), b)).collect();
    if db == Database::Postgres {
        effective.extend(c.files.iter().filter_map(|(p, b)| p.strip_prefix("postgres/").map(|rest| (rest, b))));
    }
    let brings = "a component brings scripts/<shard>/<name>/{spec.toml, body.rs, view.html}, schema.sql, seed.sql, migrations/<version>.sql, partials/<name>.html and static/<file>, each again under postgres/ where PostgreSQL needs another; its manifest and README.md stay in the reference copy";
    let text = |path: &str, bytes: &[u8], d: &mut Diags| match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            d.fix("E050", path, "the file is not UTF-8 text", "write it as UTF-8");
            String::new()
        }
    };
    for (path, bytes) in effective {
        let parts: Vec<&str> = path.split('/').collect();
        match parts.as_slice() {
            ["component.toml"] | ["README.md"] => {}
            ["schema.sql"] => r.schema = text(path, bytes, d),
            ["seed.sql"] => r.seed = text(path, bytes, d),
            ["migrations", file] => match file.strip_suffix(".sql").and_then(|n| n.parse::<u32>().ok()).filter(|n| *n >= 2) {
                Some(n) => {
                    r.steps.insert(n, text(path, bytes, d));
                }
                None => d.fix(
                    "E050",
                    path,
                    "a component's migration is named after the version it leads to",
                    "name it migrations/<version>.sql, for example migrations/2.sql: the statements that take a database from version 1 to version 2. The app's own numbers are given when it is added",
                ),
            },
            ["scripts", shard, name, file] if is_ident(shard) && is_ident(name) && ["spec.toml", "body.rs", "view.html"].contains(file) => {
                let mut content = text(path, bytes, d).into_bytes();
                // The one substitution: the layout the component's pages name.
                if let (true, Some(from), Some(to)) = (*file == "spec.toml", c.manifest.layout.as_deref(), layout)
                    && from != to
                {
                    let (old, new) = (format!("layout = \"{from}\""), format!("layout = \"{to}\""));
                    let replaced: Vec<String> =
                        String::from_utf8_lossy(&content).split('\n').map(|l| if l.trim() == old { l.replace(&old, &new) } else { l.to_string() }).collect();
                    content = replaced.join("\n").into_bytes();
                }
                r.files.insert(path.to_string(), content);
            }
            ["partials", file] if file.strip_suffix(".html").is_some_and(is_ident) => {
                r.files.insert(path.to_string(), text(path, bytes, d).into_bytes());
            }
            ["static", file] if file.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && STATIC_TYPES.contains(&ext)) => {
                r.files.insert(path.to_string(), bytes.clone());
            }
            _ => d.fix("E050", path, "a component may not bring this file", brings),
        }
    }
    // The files for the other database are not used for this app, and are copied with the
    // rest into the reference copy: they are held to the same shapes all the same.
    if db != Database::Postgres {
        for path in c.files.keys().filter(|p| p.starts_with("postgres/")) {
            let rest = &path["postgres/".len()..];
            let statements = rest == "schema.sql"
                || rest == "seed.sql"
                || rest.strip_prefix("migrations/").is_some_and(|f| f.strip_suffix(".sql").is_some_and(|n| n.parse::<u32>().is_ok()));
            if !statements && !may_bring(rest) {
                d.fix("E050", path, "a component may not bring this file", brings);
            }
        }
    }
    // A file's name may hold a parameter that is a word, never one that is text.
    for (key, _) in c.manifest.parameters.iter().filter(|(_, (kind, _))| kind == "text") {
        for path in r.files.keys().filter(|p| p.contains(&format!("__{key}__"))) {
            d.fix(
                "E050",
                path,
                format!("the file's name holds the parameter `{key}`, which is text"),
                format!("only a parameter that is a word may stand in a file's name: give [parameters.{key}] kind = \"word\" (or \"table\", \"column\")"),
            );
        }
    }
    for id in r.scripts() {
        for needed in ["spec.toml", "body.rs"] {
            if !r.files.contains_key(&format!("scripts/{id}/{needed}")) {
                d.fix(
                    "E050",
                    &format!("scripts/{id}"),
                    format!("the script has no {needed}"),
                    "a script is a folder with spec.toml and body.rs, and view.html for a page",
                );
            }
        }
    }
    r
}

/// What an adopter named at copy time, and what the app's schema said about it then. A
/// component with parameters is a template: each `__name__` in its files and paths is
/// replaced by the value. A parameter of kind `table` also brings the table's columns: a
/// line that holds `__column__` is written once per column (not for `id`), and one that
/// holds `__column:int__`, `__column:text__`, `__column:int?__` or `__column:text?__`
/// (`int*`, `text*` for both) once per column that can be edited as that type; lines that
/// follow each other are written column by column, so they stay in the table's order.
/// Lines between `__each_ref__` and `__end__` are written once per column of another table
/// that points at this one, with `__ref_table__` and `__ref_column__`.
///
/// All of it is recorded in the lock, so that what was copied can be made again exactly,
/// whatever the app's schema has become since.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params {
    pub set: BTreeMap<String, String>,
    /// `(column, kind)`: `int`, `text`, `int?`, `text?` for one that can be edited, `shown`
    /// for one that is only shown (a key to another table, a unique or checked column).
    pub columns: Vec<(String, String)>,
    /// `(table, column)` of every column elsewhere that points at the table.
    pub refs: Vec<(String, String)>,
}

impl Params {
    fn expand(&self, text: &str) -> String {
        if self.set.is_empty() {
            return text.to_string();
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let per_column = |l: &str| l.contains("__column__") || l.contains("__column:");
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            if lines[i].contains("__each_ref__") {
                let end = (i + 1..lines.len()).find(|j| lines[*j].contains("__end__")).unwrap_or(lines.len());
                for (table, column) in &self.refs {
                    out.extend(lines[i + 1..end].iter().map(|l| l.replace("__ref_table__", table).replace("__ref_column__", column)));
                }
                i = (end + 1).min(lines.len());
            } else if per_column(lines[i]) {
                let end = (i..lines.len()).find(|j| !per_column(lines[*j])).unwrap_or(lines.len());
                for (name, kind) in &self.columns {
                    for l in &lines[i..end] {
                        match l.split_once("__column:").and_then(|(_, rest)| rest.split_once("__")) {
                            // A line for one kind of column: `int`, `text?`, or `text*` for both texts.
                            Some((want, _)) => {
                                let fits = want == kind || want.strip_suffix('*').is_some_and(|w| kind.trim_end_matches('?') == w);
                                if fits {
                                    out.push(l.replace(&format!("__column:{want}__"), name));
                                }
                            }
                            None => out.push(l.replace("__column__", name)),
                        }
                    }
                }
                i = end;
            } else {
                out.push(lines[i].to_string());
                i += 1;
            }
        }
        let mut text = out.join("\n");
        for (key, value) in &self.set {
            text = text.replace(&format!("__{key}__"), value);
        }
        let mut tables: Vec<String> = Vec::new();
        for (t, _) in &self.refs {
            if !tables.contains(t) && !self.set.values().any(|v| v == t) {
                tables.push(t.clone());
            }
        }
        text.replace("__ref_tables__", &tables.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>().join(", "))
    }

    /// A resolved component with every parameter filled in: contents, and paths.
    pub fn fill(&self, r: Resolved) -> Resolved {
        if self.set.is_empty() {
            return r;
        }
        let files = r
            .files
            .into_iter()
            .map(|(path, bytes)| {
                let text_file = !path.starts_with("static/") || std::str::from_utf8(&bytes).is_ok();
                let bytes = match (text_file, String::from_utf8(bytes)) {
                    (true, Ok(text)) => self.expand(&text).into_bytes(),
                    (_, Ok(text)) => text.into_bytes(),
                    (_, Err(e)) => e.into_bytes(),
                };
                (self.expand(&path), bytes)
            })
            .collect();
        Resolved { files, schema: self.expand(&r.schema), seed: self.expand(&r.seed), steps: r.steps.into_iter().map(|(v, t)| (v, self.expand(&t))).collect() }
    }
}

/// How a column of the app can be used by a templated component, from its definition:
/// `int`, `text`, with `?` when it may be NULL; `shown` when it is of one of those types
/// and something holds its values to more than their type (a key to another table, UNIQUE,
/// CHECK, a generated value); `None` for any other type.
fn column_kind(definition: &str) -> Option<String> {
    let up = definition.to_ascii_uppercase();
    let ty = up.split_whitespace().nth(1).unwrap_or("");
    let family = if ty.contains("INT") || ty.contains("SERIAL") {
        "int"
    } else if ty.contains("CHAR") || ty.contains("TEXT") || ty.contains("CLOB") {
        "text"
    } else {
        return None;
    };
    if ["REFERENCES", "UNIQUE", "CHECK", "PRIMARY KEY", "GENERATED"].iter().any(|w| up.contains(w)) {
        return Some("shown".to_string());
    }
    Some(if up.contains("NOT NULL") { family.to_string() } else { format!("{family}?") })
}

/// The parameters of a component for this app: every one the manifest declares given
/// (`--set name=value`), each fitting its kind. `E058` otherwise, with what each is for.
fn params_for(c: &Component, app: &AppView, given: &[String], d: &mut Diags) -> Params {
    let m = &c.manifest;
    let mut p = Params::default();
    let declared = || m.parameters.iter().map(|(k, (kind, about))| format!("--set {k}=<{kind}> ({about})")).collect::<Vec<_>>().join(", ");
    for pair in given {
        match pair.split_once('=').filter(|(k, v)| m.parameters.contains_key(*k) && !v.is_empty()) {
            Some((k, v)) => {
                p.set.insert(k.to_string(), v.to_string());
            }
            None => d.fix(
                "E058",
                "component.toml",
                format!("--set {pair}: the component `{}` has no such parameter, or no value was given", m.name),
                if m.parameters.is_empty() {
                    "leave --set out: this component is copied as it is".to_string()
                } else {
                    format!("its parameters: {}", declared())
                },
            ),
        }
    }
    for (key, (_, about)) in m.parameters.iter().filter(|(k, _)| !p.set.contains_key(*k)) {
        d.fix(
            "E058",
            "component.toml",
            format!("the component `{}` needs to be told `{key}`: {about}", m.name),
            format!("add it: kumi add {} {}", m.name, declared()),
        );
    }
    if !d.ok() {
        return p;
    }
    for (key, (kind, _)) in &m.parameters {
        if let Err(rule) = value_ok(kind, &p.set[key]) {
            d.fix("E058", "component.toml", format!("--set {key}={:?}: not a value the parameter `{key}` ({kind}) can have", p.set[key]), rule);
        }
    }
    if !d.ok() {
        return p;
    }
    let statements = land::statements(&app.schema).0;
    let table_of = |name: &str| statements.iter().find(|st| land::object_of(&st.norm).is_some_and(|(o, _)| o == format!("table:{name}")));
    let mut table = None;
    // A table first: a column is a column of it.
    let mut ordered: Vec<(&String, &String)> = m.parameters.iter().map(|(key, (kind, _))| (key, kind)).collect();
    ordered.sort_by_key(|(_, kind)| kind.as_str() != "table");
    for (key, kind) in ordered {
        let value = &p.set[key];
        match kind.as_str() {
            "table" => match table_of(value) {
                None => d.fix(
                    "E058",
                    &app.schema_file,
                    format!("--set {key}={value}: {} has no table `{value}`", app.schema_file),
                    "name a table of this app, in lower case as schema.sql has it",
                ),
                Some(_) if !is_ident(value) => {
                    d.fix(
                        "E058",
                        &app.schema_file,
                        format!("--set {key}={value}: the table's name must be a lower-case word"),
                        "this component makes script and route names from it",
                    );
                }
                Some(st) => {
                    let columns = crate::migrate::table_columns(&st.norm);
                    let keyed = columns.iter().any(|(n, def)| n == "id" && def.to_ascii_uppercase().contains("PRIMARY KEY") && column_kind(def).is_some());
                    if !keyed {
                        d.fix(
                            "E058",
                            &app.schema_file,
                            format!("--set {key}={value}: the table `{value}` has no integer primary key called `id`"),
                            "the component finds a row by `id`: name a table that has one, or take the component's folder (`--from`) and change its queries",
                        );
                    }
                    p.columns = columns.iter().filter(|(n, _)| n != "id" && is_ident(n)).filter_map(|(n, def)| Some((n.clone(), column_kind(def)?))).collect();
                    // Every column elsewhere that points at this table: `col ... REFERENCES t`, or FOREIGN KEY (col) REFERENCES t.
                    let points_here = |text: &str| {
                        let up = text.to_ascii_uppercase();
                        up.split("REFERENCES ")
                            .skip(1)
                            .any(|rest| rest.split([' ', '(', ',', ')']).next().is_some_and(|t| t.trim_matches('"').eq_ignore_ascii_case(value)))
                    };
                    for other in &statements {
                        let Some(child) = land::object_of(&other.norm).and_then(|(o, _)| o.strip_prefix("table:").map(str::to_string)) else { continue };
                        for (col, def) in crate::migrate::table_columns(&other.norm) {
                            if points_here(&def) && is_ident(&col) {
                                p.refs.push((child.clone(), col));
                            }
                        }
                        for tail in other.norm.split("FOREIGN KEY").skip(1) {
                            let col = tail
                                .split_once('(')
                                .and_then(|(_, r)| r.split_once(')'))
                                .map(|(c, rest)| (c.trim().trim_matches('"').to_ascii_lowercase(), rest.to_string()));
                            if let Some((col, _)) = col.filter(|(c, rest)| is_ident(c) && points_here(rest.split(',').next().unwrap_or("")))
                                && !p.refs.contains(&(child.clone(), col.clone()))
                            {
                                p.refs.push((child.clone(), col));
                            }
                        }
                    }
                    table = Some(value.clone());
                }
            },
            "column" => {
                let texts: Vec<&str> = p.columns.iter().filter(|(_, k)| k.starts_with("text") || k == "shown").map(|(n, _)| n.as_str()).collect();
                let is_text = table.as_deref().and_then(table_of).is_some_and(|st| {
                    crate::migrate::table_columns(&st.norm).iter().any(|(n, def)| {
                        n == value && {
                            let up = def.to_ascii_uppercase();
                            let ty = up.split_whitespace().nth(1).unwrap_or("").to_string();
                            ty.contains("CHAR") || ty.contains("TEXT")
                        }
                    })
                });
                if !is_text {
                    d.fix(
                        "E058",
                        &app.schema_file,
                        format!("--set {key}={value}: `{value}` is not a text column of `{}`", table.as_deref().unwrap_or("the table")),
                        format!("name one of its text columns: {}", if texts.is_empty() { "it has none".to_string() } else { texts.join(", ") }),
                    );
                }
            }
            _ => {}
        }
    }
    p
}

/// What one script's `spec.toml` says that `add` shows or compares: read from the file's own
/// keys, as written. The checks that hold a spec to them run when the copy is verified.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub id: String,
    pub kind: String,
    /// `POST /api/keys`, as written.
    pub route: Option<String>,
    pub actor: String,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    /// Hosts it may send requests to, each with the secret it is sent.
    pub hosts: Vec<(String, Option<String>)>,
    pub mail: bool,
    pub session: bool,
    pub password: bool,
    /// The jobs it may queue (`jobs = [..]`), as `shard/name`.
    pub queues: Vec<String>,
    /// The secret an incoming request's signature is checked with.
    pub webhook: Option<String>,
    pub schedule: Option<String>,
    pub layout: Option<String>,
}

pub fn facts(id: &str, spec: &str) -> Result<Facts, String> {
    let t = spec.parse::<Table>().map_err(|e| format!("not valid TOML: {}", e.to_string().trim().replace('\n', " | ")))?;
    let text = |t: &Table, k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let effects = t.get("effects").and_then(|v| v.as_table()).cloned().unwrap_or_default();
    let list = |k: &str| {
        effects.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default()
    };
    let flag = |k: &str| effects.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    let hosts = effects
        .get("http")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| match v {
                    Value::String(h) => Some((h.clone(), None)),
                    Value::Table(h) => Some((text(h, "host")?, text(h, "secret"))),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let f = Facts {
        id: id.to_string(),
        kind: text(&t, "kind").unwrap_or_default(),
        route: text(&t, "route"),
        actor: match t.get("actor") {
            Some(Value::String(a)) => a.clone(),
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(", "),
            _ => String::new(),
        },
        reads: list("read"),
        writes: list("write"),
        hosts,
        mail: flag("mail"),
        session: flag("session"),
        password: flag("password"),
        queues: list("jobs"),
        webhook: t.get("webhook").and_then(|v| v.as_table()).and_then(|w| text(w, "secret")),
        schedule: text(&t, "schedule"),
        layout: text(&t, "layout"),
    };
    // Everything read here is shown as it is written.
    let shown =
        [&f.kind, &f.actor].into_iter().chain(&f.route).chain(&f.reads).chain(&f.writes).chain(&f.queues).chain(&f.webhook).chain(&f.schedule).chain(&f.layout);
    let shown = shown.chain(f.hosts.iter().flat_map(|(h, s)| std::iter::once(h).chain(s)));
    let bad = shown.filter_map(|text| control(text)).next();
    match bad {
        Some(c) => Err(format!("a value holds the control character `{c}`: a spec's route, actor, tables, hosts and secrets are printable text")),
        None => Ok(f),
    }
}

/// Everything a component can reach once it is in an app, put together from its specs.
#[derive(Default)]
pub struct Reach {
    /// Tables, indexes, views and triggers its schema statements define.
    pub defines: Vec<String>,
    /// Tables of the app (not its own) its scripts read, and write.
    pub reads: BTreeSet<String>,
    pub writes: BTreeSet<String>,
    /// Host to the secret it is sent, and the scripts that reach it.
    pub hosts: BTreeMap<String, (Option<String>, Vec<String>)>,
    /// Script to the secret its incoming requests are checked with.
    pub webhooks: BTreeMap<String, String>,
    pub mail: Vec<String>,
    pub session: Vec<String>,
    pub password: Vec<String>,
    /// Jobs it brings, with the schedule of those that have one.
    pub jobs: Vec<(String, Option<String>)>,
    /// Jobs it does not bring that its scripts may queue, each with the scripts that may:
    /// a job of the app, started when the component decides and with the input it gives.
    pub queues: BTreeMap<String, Vec<String>>,
    /// `(route, script, who may call it)`.
    pub routes: Vec<(String, String, String)>,
    /// Script by script, what its spec declares: `(script, how it is called, what it reaches)`.
    pub scripts: Vec<(String, String, String)>,
    /// What to read first in a component nobody tested for you: the widest things it declares.
    pub look: Vec<String>,
    /// Tables the component does not bring that its SQL files name: `(file, what in it, table)`.
    /// The specs say nothing of these, and nothing holds a schema, seed or migration file to
    /// its specs: a trigger, a view, an index, a row, a step can name any table.
    pub sql: Vec<(String, String, String)>,
}

impl Reach {
    fn secrets(&self) -> BTreeSet<String> {
        self.hosts.values().filter_map(|(s, _)| s.clone()).chain(self.webhooks.values().cloned()).collect()
    }
    fn own_tables(&self) -> BTreeSet<String> {
        self.defines.iter().filter_map(|o| o.strip_prefix("table:").or_else(|| o.strip_prefix("view:"))).map(str::to_string).collect()
    }
    fn lines(&self) -> Vec<String> {
        let own = self.own_tables();
        let list = |s: &BTreeSet<String>| if s.is_empty() { "none".to_string() } else { s.iter().cloned().collect::<Vec<_>>().join(", ") };
        let mut out =
            vec![format!("tables it brings: {}", list(&own)), format!("tables of the app it reads: {} · writes: {}", list(&self.reads), list(&self.writes))];
        match self.hosts.is_empty() {
            true => out.push("other servers: none".to_string()),
            false => {
                for (host, (secret, scripts)) in &self.hosts {
                    let sent = secret.as_ref().map_or("no secret".to_string(), |s| format!("sent {s} with every request"));
                    match host.as_str() {
                        // The widest reach there is, said as what it is.
                        "*" => out.push(format!(
                            "other servers: ANY host (\"*\": addresses the app's users register; {sent}; never this machine or a private network; from {})",
                            scripts.join(", ")
                        )),
                        _ => out.push(format!("other servers: {host} ({sent}; from {})", scripts.join(", "))),
                    }
                }
            }
        }
        for (script, secret) in &self.webhooks {
            out.push(format!("incoming webhook: {script} takes requests signed with {secret}"));
        }
        let files: BTreeSet<&String> = self.sql.iter().map(|(file, _, _)| file).collect();
        for file in files {
            let named: Vec<String> = self
                .sql
                .iter()
                .filter(|(f, _, _)| f == file)
                .map(|(_, by, table)| if by.is_empty() { table.clone() } else { format!("{by} names {table}") })
                .collect();
            let named: Vec<String> = named.iter().enumerate().filter(|(i, n)| !named[..*i].contains(n)).map(|(_, n)| n.clone()).collect();
            out.push(format!("its {file} names tables it does not bring: {}", named.join(if named.iter().any(|n| n.contains(' ')) { " · " } else { ", " })));
        }
        let who = |v: &[String]| if v.is_empty() { "no".to_string() } else { v.join(", ") };
        out.push(format!("mail: {} · sessions: {} · passwords: {}", who(&self.mail), who(&self.session), who(&self.password)));
        if !self.jobs.is_empty() {
            let jobs: Vec<String> = self.jobs.iter().map(|(j, s)| s.as_ref().map_or(j.clone(), |s| format!("{j} ({s})"))).collect();
            out.push(format!("jobs: {}", jobs.join(", ")));
        }
        for (job, scripts) in &self.queues {
            out.push(format!("jobs of the app it may queue: {job} (from {})", scripts.join(", ")));
        }
        out
    }
    /// One line per script that takes requests or runs as a job: who may call it, or when it runs.
    fn script_lines(&self) -> Vec<String> {
        let routes = self.routes.iter().map(|(route, script, actor)| format!("{script}  {route}  ({actor})"));
        routes.chain(self.jobs.iter().map(|(job, schedule)| format!("{job}  job{}", schedule.as_ref().map_or(String::new(), |s| format!(", {s}"))))).collect()
    }
    fn json(&self) -> Json {
        let strs = |v: &mut dyn Iterator<Item = &String>| Json::Arr(v.map(|s| Json::Str(s.clone())).collect());
        Json::Obj(vec![
            ("defines".into(), strs(&mut self.defines.iter())),
            ("reads".into(), strs(&mut self.reads.iter())),
            ("writes".into(), strs(&mut self.writes.iter())),
            (
                "hosts".into(),
                Json::Arr(
                    self.hosts
                        .iter()
                        .map(|(h, (secret, scripts))| {
                            Json::Obj(vec![
                                ("host".into(), Json::Str(h.clone())),
                                ("secret".into(), secret.clone().map_or(Json::Null, Json::Str)),
                                ("scripts".into(), strs(&mut scripts.iter())),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "webhooks".into(),
                Json::Arr(
                    self.webhooks
                        .iter()
                        .map(|(s, k)| Json::Obj(vec![("script".into(), Json::Str(s.clone())), ("secret".into(), Json::Str(k.clone()))]))
                        .collect(),
                ),
            ),
            (
                "statements".into(),
                Json::Arr(
                    self.sql
                        .iter()
                        .map(|(file, by, table)| {
                            Json::Obj(vec![
                                ("in".into(), Json::Str(file.clone())),
                                ("by".into(), Json::Str(by.clone())),
                                ("table".into(), Json::Str(table.clone())),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("secrets".into(), strs(&mut self.secrets().iter())),
            ("mail".into(), strs(&mut self.mail.iter())),
            ("session".into(), strs(&mut self.session.iter())),
            ("password".into(), strs(&mut self.password.iter())),
            ("jobs".into(), Json::Arr(self.jobs.iter().map(|(j, _)| Json::Str(j.clone())).collect())),
            (
                "queues".into(),
                Json::Arr(
                    self.queues
                        .iter()
                        .map(|(job, scripts)| Json::Obj(vec![("job".into(), Json::Str(job.clone())), ("scripts".into(), strs(&mut scripts.iter()))]))
                        .collect(),
                ),
            ),
            (
                "routes".into(),
                Json::Arr(
                    self.routes
                        .iter()
                        .map(|(r, s, a)| {
                            Json::Obj(vec![
                                ("route".into(), Json::Str(r.clone())),
                                ("script".into(), Json::Str(s.clone())),
                                ("actor".into(), Json::Str(a.clone())),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// The objects a schema text defines, as `table:name`, `index:name`.
fn objects(sql: &str) -> Vec<String> {
    land::statements(sql).0.iter().filter_map(|st| land::object_of(&st.norm)).map(|(o, _)| o).filter(|o| !o.starts_with("alter:")).collect()
}

/// The specs of a resolved component, read; one that is not TOML is `E050`.
fn all_facts(r: &Resolved, d: &mut Diags) -> Vec<Facts> {
    let mut out = Vec::new();
    for id in r.scripts() {
        let file = format!("scripts/{id}/spec.toml");
        let Some(bytes) = r.files.get(&file) else { continue };
        match facts(&id, &String::from_utf8_lossy(bytes)) {
            Ok(f) => out.push(f),
            Err(e) => d.fix("E050", &file, e, "correct the component's file; a component is added only when its own tests pass in the app"),
        }
    }
    out
}

/// The names a SQL statement holds outside its strings: words and quoted names, in lower case.
fn sql_names(statement: &str) -> Vec<String> {
    let c: Vec<char> = statement.chars().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < c.len() {
        match c[i] {
            // A string, to its closing quote; two quotes in it are one quote of the text.
            // PostgreSQL E'...' strings also interpret backslash escapes.
            '\'' => {
                let esc = i > 0 && matches!(c[i - 1], 'e' | 'E') && (i == 1 || !(c[i - 2].is_alphanumeric() || c[i - 2] == '_' || c[i - 2] == '$'));
                i += 1;
                while i < c.len() {
                    if esc && c[i] == '\\' {
                        i += 2;
                        continue;
                    }
                    if c[i] == '\'' {
                        if c.get(i + 1) == Some(&'\'') {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            q @ ('"' | '`' | '[') => {
                let close = if q == '[' { ']' } else { q };
                let start = i + 1;
                i = start;
                while i < c.len() && c[i] != close {
                    i += 1;
                }
                out.push(c[start..i.min(c.len())].iter().collect::<String>().to_lowercase());
                i += 1;
            }
            x if x.is_alphabetic() || x == '_' => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '$') {
                    i += 1;
                }
                out.push(c[start..i].iter().collect::<String>().to_lowercase());
            }
            _ => i += 1,
        }
    }
    out
}

/// What a component can reach in `app`. `steps_after`: the version the app holds, whose later
/// migration steps an update would write; `u32::MAX` for an add, which writes none of them.
fn reach(r: &Resolved, all: &[Facts], app: &AppView, steps_after: u32, d: &mut Diags) -> Reach {
    let mut x = Reach { defines: objects(&r.schema), ..Default::default() };
    let own = x.own_tables();
    // The SQL files: every table of the app, and of kumi itself, that a statement names.
    let theirs: BTreeSet<String> = objects(&app.schema)
        .iter()
        .filter_map(|o| o.strip_prefix("table:").or_else(|| o.strip_prefix("view:")))
        .filter(|t| !own.contains(*t))
        .map(str::to_string)
        .collect();
    let steps = r.steps.range(steps_after.saturating_add(1)..).map(|(v, text)| (format!("migrations/{v}.sql"), text.as_str()));
    for (file, text) in [("schema.sql".to_string(), r.schema.as_str()), ("seed.sql".to_string(), r.seed.as_str())].into_iter().chain(steps) {
        for st in land::statements(text).0 {
            let object = land::object_of(&st.norm).map(|(o, _)| o).filter(|_| file == "schema.sql");
            let (kind, name) = object.as_deref().and_then(|o| o.split_once(':')).unwrap_or(("", ""));
            let names = sql_names(&st.norm);
            for (i, table) in names.iter().enumerate() {
                if table.starts_with("kumi_") {
                    d.fix(
                        "E050",
                        &file,
                        format!("a statement names kumi's own table `{table}`: {}", shown(&st.norm)),
                        "a component brings tables of its own and names the app's; the queue, the mail, the sessions and the rest of kumi's tables are not a component's to read or change",
                    );
                    continue;
                }
                // A foreign key from its own table to one of the app's is what [expects] is for.
                let foreign_key = kind == "table" && i > 0 && names[i - 1] == "references";
                if !theirs.contains(table) || foreign_key {
                    continue;
                }
                let by = if kind.is_empty() || kind == "alter" { String::new() } else { format!("the {kind} {name}") };
                if !x.sql.contains(&(file.clone(), by.clone(), table.clone())) {
                    x.sql.push((file.clone(), by, table.clone()));
                }
                // A view and a table made from a query read; an index holds the app's own
                // writes to something; a row of the seed file writes; anything else may do both.
                let (reads, writes) = match (file.as_str(), kind) {
                    ("schema.sql", "view" | "table") => (true, false),
                    ("schema.sql", "index") | ("seed.sql", _) => (false, true),
                    _ => (true, true),
                };
                if reads {
                    x.reads.insert(table.clone());
                }
                if writes {
                    x.writes.insert(table.clone());
                }
            }
        }
    }
    for f in all {
        x.reads.extend(f.reads.iter().filter(|t| !own.contains(*t)).cloned());
        x.writes.extend(f.writes.iter().filter(|t| !own.contains(*t)).cloned());
        for (host, secret) in &f.hosts {
            let e = x.hosts.entry(host.clone()).or_insert((None, Vec::new()));
            e.0 = e.0.clone().or(secret.clone());
            e.1.push(f.id.clone());
        }
        if let Some(secret) = &f.webhook {
            x.webhooks.insert(f.id.clone(), secret.clone());
        }
        for job in f.queues.iter().filter(|job| !all.iter().any(|other| other.id == **job)) {
            x.queues.entry(job.clone()).or_default().push(f.id.clone());
        }
        for (on, list) in [(f.mail, &mut x.mail), (f.session, &mut x.session), (f.password, &mut x.password)] {
            if on {
                list.push(f.id.clone());
            }
        }
        match (f.kind.as_str(), &f.route) {
            ("job", _) => x.jobs.push((f.id.clone(), f.schedule.clone())),
            (_, Some(route)) => x.routes.push((route.clone(), f.id.clone(), f.actor.clone())),
            _ => {}
        }
        // The same facts once more, per script, in the words of the screen.
        let (theirs_read, theirs_written): (Vec<&String>, Vec<&String>) =
            (f.reads.iter().filter(|t| !own.contains(*t)).collect(), f.writes.iter().filter(|t| !own.contains(*t)).collect());
        let names = |v: &[&String]| v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
        let public = f.kind != "job" && f.actor.split(", ").any(|a| a == "public");
        let called = match (f.kind.as_str(), &f.route, &f.schedule) {
            ("job", _, Some(when)) => format!("job, {when}"),
            ("job", _, None) => "job".to_string(),
            (_, Some(route), _) => format!("{route} ({})", f.actor),
            _ => f.kind.clone(),
        };
        let mut does = Vec::new();
        if !f.reads.is_empty() || !f.writes.is_empty() {
            let mark = |t: &String| if own.contains(t) { t.clone() } else { format!("{t} (yours)") };
            let (r, w): (Vec<String>, Vec<String>) = (f.reads.iter().map(mark).collect(), f.writes.iter().map(mark).collect());
            if !r.is_empty() {
                does.push(format!("reads {}", r.join(", ")));
            }
            if !w.is_empty() {
                does.push(format!("writes {}", w.join(", ")));
            }
        }
        for (host, secret) in &f.hosts {
            let to = if host == "*" { "ANY host".to_string() } else { host.clone() };
            does.push(format!("requests to {to}{}", secret.as_ref().map_or(String::new(), |s| format!(" with {s}"))));
        }
        if let Some(secret) = &f.webhook {
            does.push(format!("takes requests signed with {secret}"));
        }
        for (on, what) in [(f.mail, "sends mail"), (f.session, "signs callers in and out"), (f.password, "hashes and checks passwords")] {
            if on {
                does.push(what.to_string());
            }
        }
        x.scripts.push((f.id.clone(), called, if does.is_empty() { "computes only".to_string() } else { does.join(" · ") }));
        // What is worth reading first.
        let id = &f.id;
        if f.session {
            x.look.push(format!("{id} can sign a caller in as any user and any role its body names: read scripts/{id}/body.rs"));
        }
        if public && !theirs_written.is_empty() {
            x.look.push(format!("{id} is open to anyone and writes your table{} {}", plural(theirs_written.len()), names(&theirs_written)));
        } else if !theirs_written.is_empty() {
            x.look.push(format!(
                "{id} writes your table{} {}: its queries are in scripts/{id}/spec.toml",
                plural(theirs_written.len()),
                names(&theirs_written)
            ));
        }
        if public && !theirs_read.is_empty() {
            x.look.push(format!("{id} is open to anyone and reads your table{} {}", plural(theirs_read.len()), names(&theirs_read)));
        }
        for (host, secret) in &f.hosts {
            match (host.as_str(), secret) {
                ("*", _) => x.look.push(format!("{id} sends requests to addresses decided at run time (never this machine or a private network)")),
                (_, Some(secret)) => x.look.push(format!("{id} sends {secret} to {host} with every request: set it only if that is whose secret it is")),
                (_, None) if !theirs_read.is_empty() => {
                    x.look.push(format!("{id} reads your table{} {} and sends requests to {host}", plural(theirs_read.len()), names(&theirs_read)))
                }
                _ => {}
            }
        }
        if f.mail && !theirs_read.is_empty() {
            x.look.push(format!("{id} reads your table{} {} and sends mail", plural(theirs_read.len()), names(&theirs_read)));
        }
    }
    // A trigger runs inside the database, on every change, outside every script's declared reach.
    for st in land::statements(&r.schema).0 {
        if let Some((object, table)) = land::object_of(&st.norm)
            && let Some(trigger) = object.strip_prefix("trigger:")
        {
            let whose = if own.contains(&table) { "its own table" } else { "YOUR table" };
            x.look.push(format!("the trigger {trigger} runs in the database on every change it names to {whose} {table}: read it in schema.sql"));
        }
    }
    x
}

/// What a component's statements may be: definitions of tables, indexes, views and triggers
/// for the schema file, and rows of its own tables for the seed file. Anything else (a
/// `DROP`, an `UPDATE` of the app's rows, an `ALTER` of the app's table) would run on the
/// adopter's database without being a script, so without a declared reach.
fn statements_allowed(r: &Resolved, d: &mut Diags) {
    let own: BTreeSet<String> = objects(&r.schema).iter().filter_map(|o| o.strip_prefix("table:")).map(str::to_string).collect();
    let short = |norm: &str| norm.chars().take(60).collect::<String>();
    for st in land::statements(&r.schema).0 {
        if !land::object_of(&st.norm).is_some_and(|(o, _)| !o.starts_with("alter:")) {
            d.fix(
                "E050",
                "schema.sql",
                format!("a component's schema.sql may only define things, and this statement does something else: {}", short(&st.norm)),
                "keep CREATE TABLE, CREATE INDEX, CREATE VIEW and CREATE TRIGGER there; a change to a table of an earlier version goes into migrations/<version>.sql",
            );
        }
    }
    for st in land::statements(&r.seed).0 {
        let spaced = st.norm.replace('(', " ( ");
        let words: Vec<String> = spaced.split_whitespace().take(3).map(|w| w.trim_matches(['"', '`']).to_ascii_lowercase()).collect();
        let into_own = words.len() == 3 && words[0] == "insert" && words[1] == "into" && own.contains(&words[2]);
        if !into_own {
            d.fix(
                "E050",
                "seed.sql",
                format!(
                    "a component's seed.sql may only add rows to the tables the component brings, and this statement does something else: {}",
                    short(&st.norm)
                ),
                "keep INSERT INTO <one of its own tables> there; rows for a table of the app are the app's to write",
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// The app, as far as adding needs it
// ---------------------------------------------------------------------------------------

pub struct AppView {
    pub root: PathBuf,
    pub name: String,
    pub database: Database,
    pub schema_file: String,
    pub seed_file: Option<String>,
    pub schema: String,
    pub seed: Option<String>,
    /// The names of the files in `migrations/`; `None` when the app has no such folder.
    pub migrations: Option<Vec<String>>,
    pub layouts: BTreeSet<String>,
    /// Every script's spec, as far as it could be read.
    pub scripts: Vec<Facts>,
}

pub fn app_view(root: &Path) -> Result<AppView, String> {
    let toml_text = std::fs::read_to_string(root.join("kumi.toml")).map_err(|e| format!("kumi.toml: {e}"))?;
    let t = toml_text
        .parse::<Table>()
        .map_err(|e| format!("kumi.toml is not valid TOML: {}\n  fix: run `kumi check` and correct what it reports first", e.to_string().trim()))?;
    let get = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let schema_file = get("schema").unwrap_or_else(|| "schema.sql".into());
    let seed_file = get("seed");
    let schema = std::fs::read_to_string(root.join(&schema_file)).map_err(|e| format!("{schema_file}: {e}"))?;
    let seed = match &seed_file {
        Some(f) => Some(std::fs::read_to_string(root.join(f)).map_err(|e| format!("{f}: {e}"))?),
        None => None,
    };
    let names = |dir: &str| -> Option<Vec<String>> {
        let mut v: Vec<String> = std::fs::read_dir(root.join(dir)).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
        v.sort();
        Some(v)
    };
    let mut scripts = Vec::new();
    for shard in names("scripts").unwrap_or_default() {
        for script in names(&format!("scripts/{shard}")).unwrap_or_default() {
            let id = format!("{shard}/{script}");
            if let Ok(text) = std::fs::read_to_string(root.join("scripts").join(&shard).join(&script).join("spec.toml")) {
                scripts.push(facts(&id, &text).unwrap_or(Facts { id, ..Default::default() }));
            }
        }
    }
    Ok(AppView {
        root: root.to_path_buf(),
        name: get("name").unwrap_or_default(),
        database: if get("database").as_deref() == Some("postgres") { Database::Postgres } else { Database::Sqlite },
        schema_file,
        seed_file,
        schema,
        seed,
        migrations: names("migrations").map(|v| v.into_iter().filter(|n| n.ends_with(".sql")).collect()),
        layouts: names("layouts").unwrap_or_default().iter().filter_map(|n| n.strip_suffix(".html")).filter(|n| *n != "error").map(str::to_string).collect(),
        scripts,
    })
}

// ---------------------------------------------------------------------------------------
// The lock
// ---------------------------------------------------------------------------------------

/// One component in `components.lock`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub version: u32,
    pub source: String,
    pub database: String,
    pub layout: Option<String>,
    /// The migration `add` wrote, when the app has migrations.
    pub migration: Option<String>,
    /// For a component from a git repository: the address, the ref asked for, the commit read.
    pub origin: Option<Origin>,
    /// The component this was copied from, when it was added under another name (`--as`).
    pub component: Option<String>,
    /// The parameters it was copied with, and the columns they stood for then.
    pub params: Params,
    /// Every file as it was copied (path in the app), and `schema.sql` and `seed.sql` for the
    /// statements: SHA-256 of the bytes.
    pub files: BTreeMap<String, String>,
}

pub fn read_lock(root: &Path) -> Result<BTreeMap<String, Entry>, String> {
    match std::fs::read_to_string(root.join(LOCK)) {
        Ok(text) => parse_lock(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{LOCK}: {e}")),
    }
}

/// Two versions of the lock that both grew from `base`, combined component by component:
/// `theirs`, with what `ours` added, changed or removed since `base`. A lock is a list of
/// components, and two branches that each add one did nothing that conflicts, though as
/// text both wrote the same lines of the file. `Err` names a component both sides added or
/// changed in different ways. `renamed` are migrations of `ours` that were given new names
/// on the way: the entry that recorded one follows it.
pub fn merge_locks(base: &str, ours: &str, theirs: &str, renamed: &[(String, String)]) -> Result<String, String> {
    let (b, mut o, mut t) = (parse_lock(base)?, parse_lock(ours)?, parse_lock(theirs)?);
    for entry in o.values_mut() {
        if let Some((_, new)) = renamed.iter().find(|(old, _)| entry.migration.as_ref() == Some(old)) {
            entry.migration = Some(new.clone());
        }
    }
    let names: BTreeSet<String> = b.keys().chain(o.keys()).cloned().collect();
    for name in names {
        let (was, mine, their) = (b.get(&name), o.get(&name), t.get(&name));
        // A migration's new name is no change of the component.
        let same = |x: Option<&Entry>, y: Option<&Entry>| match (x, y) {
            (Some(x), Some(y)) => Entry { migration: None, ..x.clone() } == Entry { migration: None, ..y.clone() },
            (None, None) => true,
            _ => false,
        };
        if same(was, mine) {
            continue; // this side left it alone: the other side's stands
        }
        if !same(was, their) && !same(mine, their) {
            return Err(name);
        }
        match mine {
            Some(entry) if !same(mine, their) => {
                t.insert(name, entry.clone());
            }
            Some(_) => {}
            None => {
                t.remove(&name);
            }
        }
    }
    Ok(lock_text(&t))
}

fn parse_lock(text: &str) -> Result<BTreeMap<String, Entry>, String> {
    let bad = |what: String| {
        format!("{LOCK}: {what}\n  fix: the file is written by `kumi add` and `kumi component update`; take it back from git (`git checkout {LOCK}`)")
    };
    let t = text.parse::<Table>().map_err(|e| bad(format!("not valid TOML: {}", e.to_string().trim().replace('\n', " | "))))?;
    let mut out = BTreeMap::new();
    for (name, v) in &t {
        let Value::Table(c) = v else { return Err(bad(format!("`{name}` is not a table"))) };
        // What is read here becomes paths and lines of specs later (`status`, `update`): it
        // is held to what `add` writes, so that a changed lock cannot name anything else.
        if !name_ok(name) {
            return Err(bad(format!("`{name}` cannot name a component")));
        }
        let text = |k: &str| c.get(k).and_then(|v| v.as_str()).map(str::to_string);
        if let Some(layout) = text("layout").filter(|l| l.is_empty() || l.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))) {
            return Err(bad(format!("[{name}] layout = {layout:?} cannot name a layout")));
        }
        if let Some(Value::Table(files)) = c.get("files")
            && let Some(path) = files.keys().find(|p| !["schema.sql", "seed.sql"].contains(&p.as_str()) && !may_bring(p))
        {
            return Err(bad(format!("[{name}.files] names {path:?}, which is not a file a component brings")));
        }
        let version = c
            .get("version")
            .and_then(|v| v.as_integer())
            .filter(|n| (1..=i64::from(u32::MAX)).contains(n))
            .ok_or_else(|| bad(format!("[{name}] has no version")))?;
        let files = match c.get("files") {
            Some(Value::Table(f)) => f.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(),
            _ => BTreeMap::new(),
        };
        out.insert(
            name.clone(),
            Entry {
                version: version as u32,
                source: text("source").unwrap_or_else(|| "kumi".into()),
                database: text("database").unwrap_or_else(|| "sqlite".into()),
                layout: text("layout"),
                migration: text("migration"),
                component: text("component"),
                origin: text("url").map(|url| Origin { url, reference: text("ref"), commit: text("commit").unwrap_or_default() }),
                params: {
                    let pairs = |k: &str| -> Vec<(String, String)> {
                        c.get(k)
                            .and_then(|v| v.as_array())
                            .map(|a| {
                                a.iter().filter_map(|v| v.as_str()).filter_map(|x| x.split_once(':')).map(|(a, b)| (a.to_string(), b.to_string())).collect()
                            })
                            .unwrap_or_default()
                    };
                    let set = match c.get("set") {
                        Some(Value::Table(t)) => t.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(),
                        _ => BTreeMap::new(),
                    };
                    Params { set, columns: pairs("columns"), refs: pairs("refs") }
                },
                files,
            },
        );
    }
    Ok(out)
}

fn lock_text(lock: &BTreeMap<String, Entry>) -> String {
    let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut out = String::from(
        "# Written by `kumi add` and `kumi component update`: the components copied into this\n# app, and every file as it was copied. Commit it; do not edit it. `kumi component status`\n# reads it to say what the app changed since.\n",
    );
    for (name, e) in lock {
        out.push_str(&format!("\n[{name}]\nversion = {}\nsource = {}\ndatabase = {}\n", e.version, q(&e.source), q(&e.database)));
        if let Some(l) = &e.layout {
            out.push_str(&format!("layout = {}\n", q(l)));
        }
        if let Some(m) = &e.migration {
            out.push_str(&format!("migration = {}\n", q(m)));
        }
        if let Some(c) = &e.component {
            out.push_str(&format!("component = {}\n", q(c)));
        }
        if let Some(o) = &e.origin {
            out.push_str(&format!("url = {}\n", q(&o.url)));
            if let Some(r) = &o.reference {
                out.push_str(&format!("ref = {}\n", q(r)));
            }
            out.push_str(&format!("commit = {}\n", q(&o.commit)));
        }
        if !e.params.set.is_empty() {
            let list = |v: &[(String, String)]| v.iter().map(|(a, b)| q(&format!("{a}:{b}"))).collect::<Vec<_>>().join(", ");
            out.push_str(&format!("columns = [{}]\nrefs = [{}]\n\n[{name}.set]\n", list(&e.params.columns), list(&e.params.refs)));
            for (k, v) in &e.params.set {
                out.push_str(&format!("{k} = {}\n", q(v)));
            }
        }
        out.push_str(&format!("\n[{name}.files]\n"));
        for (path, h) in &e.files {
            out.push_str(&format!("{} = {}\n", q(path), q(h)));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// The plan: what would be written
// ---------------------------------------------------------------------------------------

/// What adding or updating a component writes into an app.
#[derive(Default)]
pub struct Plan {
    /// Files written, by path in the app.
    pub writes: Files,
    /// Files removed (an update only).
    pub removes: Vec<String>,
    /// The app's schema file as it will be, when it changes, and what is new in it.
    pub schema: Option<String>,
    pub schema_adds: Vec<String>,
    pub seed: Option<String>,
    /// `(file name, text)` of the migration to write.
    pub migration: Option<(String, String)>,
    /// Things worth saying that are no refusal.
    pub notes: Vec<String>,
}

/// The app's next migration name, after its last, in the width its files use.
fn next_migration(existing: &[String], name: &str) -> String {
    let (n, width) = existing.iter().filter_map(|m| land::migration_number(m)).max().unwrap_or((0, 4));
    format!("{:0width$}_{name}.sql", n + 1, width = width)
}

fn marked(c: &Component, what: &str, text: &str) -> String {
    format!(
        "\n\n-- {what} of the component `{}` (version {}), added by `kumi add`. They are this app's now.\n{}",
        c.manifest.name,
        c.manifest.version,
        text.trim_start_matches('\n')
    )
}

/// What a component expects of the app and the app lacks, and what it brings that is taken.
fn refusals(c: &Component, r: &Resolved, all: &[Facts], app: &AppView, d: &mut Diags) {
    let name = &c.manifest.name;
    let never = "`kumi add` never overwrites";
    // Scripts.
    for id in r.scripts() {
        if app.root.join("scripts").join(&id).exists() {
            d.fix(
                "E053",
                &format!("scripts/{id}"),
                format!("the component `{name}` brings the script `{id}`, and the app already has a script there"),
                format!("{never}: rename the app's scripts/{id} (and its links), or remove it if the component's replaces it, then add again"),
            );
        }
    }
    // Partials and static files.
    for path in r.files.keys().filter(|p| !p.starts_with("scripts/")) {
        if app.root.join(path).exists() {
            d.fix(
                "E053",
                path,
                format!("the component `{name}` brings {path}, and the app already has a file of that name"),
                format!("{never}: rename the app's {path} (and the views that include or link it), then add again"),
            );
        }
    }
    // Tables, indexes, views and triggers.
    let theirs: BTreeSet<String> = objects(&app.schema).into_iter().collect();
    for object in objects(&r.schema) {
        if theirs.contains(&object) {
            let shown = object.replace(':', " `") + "`";
            d.fix(
                "E053",
                &app.schema_file,
                format!("the component `{name}` defines the {shown}, and {} already defines one of that name", app.schema_file),
                format!(
                    "{never}, and one name is one {}: rename the app's (with a migration), or leave the component out",
                    object.split(':').next().unwrap_or("table")
                ),
            );
        }
    }
    // Routes and job names.
    for f in all {
        let shape = f.route.as_deref().filter(|_| f.kind != "job").map(land::route_shape);
        for other in &app.scripts {
            if let (Some(a), Some(b)) = (&shape, other.route.as_deref().filter(|_| other.kind != "job").map(land::route_shape))
                && *a == b
            {
                d.fix(
                    "E053",
                    &format!("scripts/{}/spec.toml", other.id),
                    format!("the route {a} belongs to the app's script `{}`, and the component's `{}` wants it too", other.id, f.id),
                    "a method and a path belong to one script: give the app's script another route, then add again (or add, and change the component's copy, by taking it with --from a folder of your own)",
                );
            }
            if f.kind == "job" && other.kind == "job" && f.id != other.id && f.id.replace('/', "_") == other.id.replace('/', "_") {
                d.fix(
                    "E053",
                    &format!("scripts/{}/spec.toml", other.id),
                    format!(
                        "the job name `{}` is given by the app's `{}` and by the component's `{}` (a job is queued as cx.jobs.<shard>_<name>)",
                        f.id.replace('/', "_"),
                        other.id,
                        f.id
                    ),
                    "rename the app's job, then add again",
                );
            }
        }
    }
    expectations(c, all, app, d);
}

/// What a component expects of the app and the app lacks: a table or column under
/// `[expects]`, the layout its pages name.
fn expectations(c: &Component, all: &[Facts], app: &AppView, d: &mut Diags) {
    let name = &c.manifest.name;
    let app_statements = land::statements(&app.schema).0;
    for (table, cols) in &c.manifest.expects {
        let found =
            app_statements.iter().find(|st| land::object_of(&st.norm).is_some_and(|(o, _)| o == format!("table:{table}") || o == format!("view:{table}")));
        let wanted: Vec<String> = cols.iter().map(|(c, t)| format!("{c} ({t})")).collect();
        let Some(st) = found else {
            d.fix(
                "E054",
                &app.schema_file,
                format!("the component `{name}` expects a table `{table}` with {}, and {} has no such table", wanted.join(", "), app.schema_file),
                format!(
                    "add the table to {} first, or take the component's folder (`--from`) and change its queries to the table this app has",
                    app.schema_file
                ),
            );
            continue;
        };
        if !st.norm.to_ascii_lowercase().starts_with("create table") {
            continue; // a view: its columns are not read here; the queries are checked when the copy is verified
        }
        let have = crate::migrate::table_columns(&st.norm);
        for (col, ty) in cols {
            let family = |def: &str| {
                let up = def.to_ascii_uppercase();
                let ty = up.split_whitespace().nth(1).unwrap_or("").to_string();
                if ty.contains("INT") || ty.contains("SERIAL") {
                    "int"
                } else if ty.contains("CHAR") || ty.contains("TEXT") || ty.contains("CLOB") {
                    "text"
                } else if ty.contains("BOOL") {
                    "bool"
                } else {
                    "other"
                }
            };
            match have.iter().find(|(n, _)| n == col) {
                None => d.fix(
                    "E054",
                    &app.schema_file,
                    format!("the component `{name}` expects `{table}.{col}` ({ty}), and the app's `{table}` has no such column (it has {})", have.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")),
                    format!("add the column to `{table}` (with a migration), or take the component's folder (`--from`) and change its queries to the column this app has"),
                ),
                Some((_, def)) if ty != "any" && family(def) != ty => d.fix(
                    "E054",
                    &app.schema_file,
                    format!("the component `{name}` expects `{table}.{col}` to be {ty}, and the app defines it as `{def}`"),
                    format!("the component's queries pass and compare it as {ty}: take the component's folder (`--from`) and change them, or change the column"),
                ),
                Some(_) => {}
            }
        }
    }
    // The layout its pages name.
    let wanted: BTreeSet<&str> = all.iter().filter(|f| f.kind == "page").filter_map(|f| f.layout.as_deref()).collect();
    for l in wanted {
        if !app.layouts.contains(l) {
            let have: Vec<&str> = app.layouts.iter().map(String::as_str).collect();
            let fix = match (have.is_empty(), c.manifest.layout.as_deref() == Some(l) || c.manifest.layout.is_some()) {
                (true, _) => format!("create layouts/{l}.html (a page shell with {{{{ title }}}} and {{{{ content }}}}), then add again"),
                (false, true) => {
                    format!("name the layout its pages should use instead: `kumi add {name} --layout {}` (this app has: {})", have[0], have.join(", "))
                }
                (false, false) => format!("create layouts/{l}.html; this app has: {}", have.join(", ")),
            };
            d.fix("E054", "layouts", format!("the component's pages use the layout `{l}`, and the app has no layouts/{l}.html"), fix);
        }
    }
}

/// Routes of the component and of the app that are not the same and still fit some of the
/// same addresses: `GET /invoices/export` beside `GET /invoices/:id`. The router answers
/// with the one whose part is written out, so a component can stand in front of a page of
/// the app without taking its route. Not refused (it is how a fixed page beside a
/// parameter is meant to work), and said.
fn overlaps(all: &[Facts], app: &AppView) -> Vec<String> {
    let parts = |f: &Facts| -> Option<(String, Vec<String>)> {
        let route = f.route.as_deref().filter(|_| f.kind != "job")?;
        let (method, path) = route.trim().split_once(' ')?;
        Some((method.to_ascii_uppercase(), path.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect()))
    };
    let mut out = Vec::new();
    for f in all {
        let Some((method, segs)) = parts(f) else { continue };
        for other in &app.scripts {
            let Some((their_method, theirs)) = parts(other) else { continue };
            let fits = method == their_method
                && segs.len() == theirs.len()
                && segs.iter().zip(&theirs).all(|(a, b)| a == b || a.starts_with(':') || b.starts_with(':'));
            let same = segs.iter().zip(&theirs).all(|(a, b)| a.starts_with(':') == b.starts_with(':'));
            if fits && !same {
                out.push(format!(
                    "the component's `{}` ({}) and the app's `{}` ({}) fit some of the same addresses: where both fit, the one with the part written out answers",
                    f.id,
                    f.route.as_deref().unwrap_or(""),
                    other.id,
                    other.route.as_deref().unwrap_or("")
                ));
            }
        }
    }
    out
}

/// The plan for adding `r` to an app that does not have the component.
fn plan_add(c: &Component, r: &Resolved, app: &AppView) -> Plan {
    let mut p = Plan { writes: r.files.clone(), ..Default::default() };
    if !r.schema.trim().is_empty() {
        p.schema = Some(land::merge_statements("", &marked(c, "Tables", &r.schema), &app.schema));
        p.schema_adds = objects(&r.schema);
        if let Some(existing) = &app.migrations {
            let file = next_migration(existing, &format!("add_{}", c.manifest.name.replace('-', "_")));
            let text =
                format!("-- The schema of the component `{}` (version {}), added by `kumi add`.\n{}\n", c.manifest.name, c.manifest.version, r.schema.trim());
            p.migration = Some((file, text));
        }
    }
    if !r.seed.trim().is_empty() {
        match &app.seed {
            Some(seed) => p.seed = Some(land::merge_statements("", &marked(c, "Development rows", &r.seed), seed)),
            None => p.notes.push("the component has rows for development, and this app has no seed file: they were left out".to_string()),
        }
    }
    p
}

// ---------------------------------------------------------------------------------------
// The copy the plan is verified in
// ---------------------------------------------------------------------------------------

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(|e| err(to, e))?;
        for e in std::fs::read_dir(from).map_err(|e| err(from, e))?.flatten() {
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
    } else if from.is_file() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| err(parent, e))?;
        }
        std::fs::copy(from, to).map_err(|e| err(from, e))?;
    }
    Ok(())
}

fn write_file(root: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))
}

/// The app's own files, copied to `.kumi/<what>/app`. The copy keeps its `.kumi` folder
/// from one run to the next; everything else in it is replaced.
fn stage(app: &AppView, what: &str) -> Result<PathBuf, String> {
    let home = app.root.join(".kumi").join(what).join("app");
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    for e in std::fs::read_dir(&home).into_iter().flatten().flatten().filter(|e| e.file_name() != ".kumi") {
        let _ = if e.path().is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
    }
    let mut items: Vec<&str> = vec![
        "kumi.toml",
        &app.schema_file,
        "queries.toml",
        "types.toml",
        "helpers",
        "fixtures",
        "islands",
        "migrations",
        "scripts",
        "layouts",
        "partials",
        "static",
    ];
    if let Some(seed) = &app.seed_file {
        items.push(seed);
    }
    for item in items {
        copy_tree(&app.root.join(item), &home.join(item))?;
    }
    // The files the app's examples give as input (`{ file = "fixtures/a.png" }`) are part of
    // what its tests read: without them the copy would not pass where the app does.
    for shard in std::fs::read_dir(app.root.join("scripts")).into_iter().flatten().flatten() {
        for script in std::fs::read_dir(shard.path()).into_iter().flatten().flatten() {
            let Ok(spec) = std::fs::read_to_string(script.path().join("spec.toml")) else { continue };
            for file in crate::plan::example_files(&spec) {
                let rel = Path::new(&file);
                let inside = !rel.is_absolute() && rel.components().all(|c| matches!(c, std::path::Component::Normal(_)));
                if inside && app.root.join(rel).is_file() && !home.join(rel).exists() {
                    if let Some(parent) = home.join(rel).parent() {
                        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
                    }
                    std::fs::copy(app.root.join(rel), home.join(rel)).map_err(|e| format!("{file}: {e}"))?;
                }
            }
        }
    }
    Ok(home)
}

/// Write a plan into a folder: the copy, and then the app.
fn apply(dir: &Path, app: &AppView, plan: &Plan) -> Result<(), String> {
    for path in &plan.removes {
        let _ = std::fs::remove_file(dir.join(path));
        // A script folder left empty goes too, and its shard's when that was the last.
        let mut at = dir.join(path);
        while at.pop() && at != dir && std::fs::remove_dir(&at).is_ok() {}
    }
    for (path, bytes) in &plan.writes {
        write_file(dir, path, bytes)?;
    }
    if let Some(schema) = &plan.schema {
        write_file(dir, &app.schema_file, schema.as_bytes())?;
    }
    if let (Some(seed), Some(file)) = (&plan.seed, &app.seed_file) {
        write_file(dir, file, seed.as_bytes())?;
    }
    if let Some((file, text)) = &plan.migration {
        write_file(dir, &format!("migrations/{file}"), text.as_bytes())?;
    }
    Ok(())
}

/// What verifying the copy found, as `E055` problems when it did not pass.
fn verify(dir: &Path, name: &str, quiet: bool, d: &mut Diags) -> land::Proof {
    let proof = land::prove(dir, quiet);
    let untouched = "the app was not touched";
    let whose = |file: &str| if file.starts_with("scripts/") { "" } else { " (a file of the app, as it would be with the component)" };
    match &proof.stopped {
        None => {}
        Some(Stopped::Unreadable(list)) | Some(Stopped::Diags(list)) => {
            for x in list {
                let fix = match &x.fix {
                    Some(f) => format!("{f}. {untouched}"),
                    None => format!("`kumi docs {}` explains the check. {untouched}", x.code),
                };
                d.fix("E055", &x.file, format!("with `{name}` in it the app does not pass `kumi check`{}: [{}] {}", whose(&x.file), x.code, x.msg), fix);
            }
        }
        Some(Stopped::Check(text)) => d.fix(
            "E055",
            &format!("the app with `{name}`"),
            format!("with `{name}` in it the app does not compile:\n{}", text.trim_end()),
            format!("{untouched}. If the failure is in the component's own script, the component does not fit this app as it is: take its folder (`--from`), change it, and add that"),
        ),
        Some(Stopped::Test(text)) => d.fix(
            "E055",
            &format!("the app with `{name}`"),
            format!("with `{name}` in it a test fails:\n{}", text.trim_end()),
            format!("{untouched}. A failing test of the component usually means an invariant or a table of this app it did not expect: take its folder (`--from`), change it, and add that"),
        ),
    }
    proof
}

// ---------------------------------------------------------------------------------------
// The commands
// ---------------------------------------------------------------------------------------

fn diag_json(x: &Diag) -> Json {
    let mut o = vec![
        ("code".to_string(), Json::Str(x.code.to_string())),
        ("file".to_string(), Json::Str(x.file.clone())),
        ("message".to_string(), Json::Str(x.msg.clone())),
    ];
    if let Some(f) = &x.fix {
        o.push(("fix".to_string(), Json::Str(f.clone())));
    }
    Json::Obj(o)
}

/// `kumi components`: the first-party components this kumi carries.
/// The manifest of a component this kumi carries.
pub fn first_party_manifest(name: &str) -> Option<Manifest> {
    first_party(name).and_then(|files| manifest_of(&files, &mut Diags::default()))
}

/// A problem in a script that came from a component is the component's to fix first: its
/// newer version usually has the fix, and an edit by hand makes the script the app's own for
/// every update after. So the fix line of such a problem names `kumi component update`
/// and keeps the hand edit as the way when there is no newer version. Done for the checks
/// a newer kumi adds to scripts that passed before (`E082`).
pub fn name_updates(root: &Path, d: &mut Diags) {
    if !d.list.iter().any(|x| x.code == "E082") {
        return;
    }
    let Ok(lock) = read_lock(root) else { return };
    for diag in d.list.iter_mut().filter(|x| x.code == "E082") {
        let Some((name, entry)) = lock.iter().find(|(_, e)| e.files.contains_key(&diag.file)) else { continue };
        let Some(by_hand) = diag.fix.take() else { continue };
        let newer = (entry.source == "kumi").then(|| first_party_manifest(entry.component.as_deref().unwrap_or(name))).flatten().map(|m| m.version);
        diag.fix = Some(match newer {
            Some(v) if v > entry.version => format!(
                "this script came from the component `{name}` (version {} here, {v} in this kumi, which has the fix): run `kumi component update {name}`. Only if you want to keep the script as it is here, by hand: {by_hand}",
                entry.version
            ),
            Some(_) => format!("this script came from the component `{name}`, and this kumi carries no newer version of it, so by hand: {by_hand}"),
            None => format!(
                "this script came from the component `{name}`: `kumi component update {name}` brings a newer version if where it came from has one (`kumi component status` says). Otherwise by hand: {by_hand}"
            ),
        });
    }
}

/// The names of the components this kumi carries, each with the parameters it must be told.
pub fn first_party_names() -> Vec<(String, Vec<String>)> {
    COMPONENTS
        .iter()
        .map(|(name, _)| {
            let parameters = first_party(name)
                .and_then(|files| manifest_of(&files, &mut Diags::default()))
                .map_or_else(Vec::new, |m| m.parameters.keys().cloned().collect());
            (name.to_string(), parameters)
        })
        .collect()
}

pub fn list(json: bool) -> i32 {
    let mut rows = Vec::new();
    for (name, _) in COMPONENTS {
        let mut d = Diags::default();
        if let Some(m) = first_party(name).and_then(|files| manifest_of(&files, &mut d)) {
            rows.push(m);
        }
    }
    if json {
        let list = rows
            .iter()
            .map(|m| {
                Json::Obj(vec![
                    ("name".into(), Json::Str(m.name.clone())),
                    ("version".into(), Json::Int(i64::from(m.version))),
                    ("summary".into(), Json::Str(m.summary.clone())),
                    ("databases".into(), Json::Arr(m.databases.iter().map(|x| Json::Str(x.clone())).collect())),
                ])
            })
            .collect();
        println!("{}", Json::Arr(list).to_text());
        return 0;
    }
    if rows.is_empty() {
        println!("this kumi carries no components; a component in a folder is added with `kumi add <name> --from <folder>`");
        return 0;
    }
    let width = rows.iter().map(|m| m.name.len()).max().unwrap_or(0);
    for m in &rows {
        println!("{:<width$}  {:>3}  {}  ({})", m.name, m.version, m.summary, m.databases.join(", "));
    }
    println!("\nkumi add <name> copies one into the app as code the app owns; --dry-run shows what it would add and what it can reach. kumi docs components");
    0
}

pub struct AddArgs {
    pub name: Option<String>,
    /// `--as <name>`: the name it has in this app, when one component is added more than once.
    pub as_name: Option<String>,
    /// `--set name=value`, as often as given.
    pub set: Vec<String>,
    pub from: Option<PathBuf>,
    pub layout: Option<String>,
    pub dry_run: bool,
    pub json: bool,
    /// Leave the list of next steps out: whoever called says them together (`kumi init --with`).
    pub quiet_next: bool,
}

/// `kumi add <name>`.
pub fn add(root: &Path, a: &AddArgs) -> i32 {
    let started = Instant::now();
    let Some(component) = &a.name else {
        eprintln!(
            "usage: kumi add <component> [--from <folder>] [--layout <name>] [--set <name>=<value>] [--as <name>] [--dry-run] [--json]\n  `kumi components` lists the components this kumi carries"
        );
        return 2;
    };
    // The name it has in this app: the component's own, unless it is added under another.
    let name = a.as_name.as_ref().unwrap_or(component);
    if !name_ok(name) {
        eprintln!("kumi: --as {name}: a component's name in an app is lower-case letters, digits and hyphens, starting with a letter");
        return 2;
    }
    let app = match app_view(root) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let lock = match read_lock(root) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let mut d = Diags::default();
    let mut out: Vec<(String, Json)> = vec![("component".into(), Json::Str(name.clone())), ("dry_run".into(), Json::Bool(a.dry_run))];
    // Everything that is said, and decided, before anything is written.
    let found = find(component, a.from.as_deref(), &mut d);
    let mut decided = None;
    if let Some(c) = &found {
        let m = &c.manifest;
        out.push(("version".into(), Json::Int(i64::from(m.version))));
        out.push(("source".into(), Json::Str(c.source.to_string())));
        if lock.contains_key(name) || root.join(REFERENCE).join(name).exists() {
            d.fix(
                "E051",
                LOCK,
                format!("the component `{name}` is already in this app{}", lock.get(name).map_or(String::new(), |e| format!(" (version {})", e.version))),
                format!("its files are the app's own now: change them as you would any script. `kumi component status {name}` says what changed since the copy, `kumi component update {name}` brings a newer version in"),
            );
        } else if !m.databases.iter().any(|x| x == app.database.name()) {
            d.fix(
                "E052",
                "component.toml",
                format!("the component `{name}` has files for {}, and this app is on {}", m.databases.join(" and "), app.database.name()),
                format!("SQL is never translated: take the component's folder (`--from`), write its queries and schema for {} (under postgres/ for PostgreSQL), and add that", app.database.name()),
            );
        } else {
            if a.layout.is_some() && m.layout.is_none() {
                d.fix("E050", "component.toml", format!("--layout was given, and the component `{name}` names no layout to replace"), "leave --layout out");
            }
            let params = params_for(c, &app, &a.set, &mut d);
            let r = match d.ok() {
                true => params.fill(resolve(c, app.database, a.layout.as_deref(), &mut d)),
                // A value that was refused is written nowhere, not even into what is shown.
                false => resolve(c, app.database, a.layout.as_deref(), &mut d),
            };
            filled_paths_ok(&r, &mut d);
            let all = all_facts(&r, &mut d);
            let x = reach(&r, &all, &app, u32::MAX, &mut d);
            if !params.set.is_empty() {
                out.push(("set".into(), Json::Obj(params.set.iter().map(|(k, v)| (k.clone(), Json::Str(v.clone()))).collect())));
            }
            // Every secret is described, and nothing is described that no script names.
            let named = x.secrets();
            for s in named.iter().filter(|s| !m.settings.contains_key(*s)) {
                d.fix(
                    "E050",
                    "component.toml",
                    format!("the component's scripts name the secret `{s}`, and its manifest does not say what to put there"),
                    format!("add under [settings]: {s} = \"what the adopter must set it to\""),
                );
            }
            for s in m.settings.keys().filter(|s| !named.contains(*s)) {
                d.fix(
                    "E050",
                    "component.toml",
                    format!("[settings] describes `{s}`, which none of the component's scripts names"),
                    "remove the line, or name the secret where it is used (a host's `secret`, or [webhook] secret)",
                );
            }
            statements_allowed(&r, &mut d);
            if d.ok() {
                refusals(c, &r, &all, &app, &mut d);
            }
            let mut plan = plan_add(c, &r, &app);
            plan.notes.extend(overlaps(&all, &app));
            decided = Some((r, x, plan, params));
        }
    }
    if let (Some(c), Some((r, x, plan, params))) = (&found, &decided) {
        let m = &c.manifest;
        let scripts = r.scripts();
        let others: Vec<&String> = r.files.keys().filter(|p| !p.starts_with("scripts/")).collect();
        if !a.json {
            println!(
                "kumi add: `{name}` {} ({}) into `{}`: {}",
                m.version,
                match (c.source, &c.origin) {
                    ("kumi", _) => "first-party".to_string(),
                    (_, Some(o)) => format!("from {}", o.url),
                    _ => "from a folder".to_string(),
                },
                app.name,
                m.summary
            );
            if c.source != "kumi" {
                if let Some(o) = &c.origin {
                    println!("  commit {}{}", o.commit, o.reference.as_ref().map_or(" (the repository's default branch)".to_string(), |r| format!(" ({r})")));
                }
                println!("  This is code from elsewhere. kumi's own tests never ran it, and its summary above is its author's.");
                println!("  What follows is not the author's: it is read from the specs that `kumi check` holds the SQL to");
                println!("  and the server holds the scripts to: a script reaches no table, no other server, no mail and no");
                println!("  session beyond what its line names. What it does within that is its code, and yours to read.");
            }
            if !params.set.is_empty() {
                let told: Vec<String> = params.set.iter().map(|(k, v)| format!("{k} = {v}")).collect();
                let edited: Vec<&str> = params.columns.iter().filter(|(_, k)| k != "shown").map(|(n, _)| n.as_str()).collect();
                let shown: Vec<&str> = params.columns.iter().filter(|(_, k)| k == "shown").map(|(n, _)| n.as_str()).collect();
                println!("  made for: {}", told.join(", "));
                // Only a component whose files are written column by column edits columns.
                let by_column = c.files.values().any(|bytes| bytes.windows(8).any(|w| w == b"__column"));
                if by_column && !params.columns.is_empty() {
                    println!(
                        "    columns it edits: {} · only shows: {}",
                        if edited.is_empty() { "none".to_string() } else { edited.join(", ") },
                        if shown.is_empty() { "none".to_string() } else { shown.join(", ") }
                    );
                }
            }
            println!("  adds {} script{}:", scripts.len(), plural(scripts.len()));
            for (route, script, actor) in &x.routes {
                println!("    {script}  {route}  ({actor})");
            }
            for (job, schedule) in &x.jobs {
                println!("    {job}  job{}", schedule.as_ref().map_or(String::new(), |s| format!(", {s}")));
            }
            if !others.is_empty() {
                println!("  adds {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
            }
            if !plan.schema_adds.is_empty() {
                println!("  adds to {}: {}", app.schema_file, plan.schema_adds.iter().map(|o| o.replace(':', " ")).collect::<Vec<_>>().join(", "));
            }
            if let (Some(_), Some(f)) = (&plan.seed, &app.seed_file) {
                println!("  adds rows for development to {f}");
            }
            if let Some((file, _)) = &plan.migration {
                println!("  adds migrations/{file}");
            }
            for n in &plan.notes {
                println!("  note: {n}");
            }
            println!("  what it can reach, by its scripts' specs:");
            for line in x.lines() {
                println!("    {line}");
            }
            if c.source != "kumi" {
                println!("  script by script:");
                let wide = x.scripts.iter().map(|(id, _, _)| id.len()).max().unwrap_or(0);
                for (id, called, does) in &x.scripts {
                    println!("    {id:wide$}  {called}");
                    println!("    {:wide$}    {does}", "");
                }
                match x.look.is_empty() {
                    true => println!("  read first: nothing stands out; it touches only the tables it brings, and no other server"),
                    false => {
                        println!("  read first ({}):", x.look.len());
                        for line in &x.look {
                            println!("    - {line}");
                        }
                    }
                }
            }
        }
        if let Some(o) = &c.origin {
            out.push((
                "origin".into(),
                Json::Obj(vec![
                    ("url".into(), Json::Str(o.url.clone())),
                    ("ref".into(), o.reference.clone().map_or(Json::Null, Json::Str)),
                    ("commit".into(), Json::Str(o.commit.clone())),
                ]),
            ));
        }
        out.push(("look".into(), Json::Arr(x.look.iter().map(|s| Json::Str(s.clone())).collect())));
        out.push(("summary".into(), Json::Str(m.summary.clone())));
        out.push(("scripts".into(), Json::Arr(scripts.iter().map(|s| Json::Str(s.clone())).collect())));
        out.push(("files".into(), Json::Arr(r.files.keys().map(|s| Json::Str(s.clone())).collect())));
        out.push(("schema_adds".into(), Json::Arr(plan.schema_adds.iter().map(|s| Json::Str(s.clone())).collect())));
        out.push(("migration".into(), plan.migration.as_ref().map_or(Json::Null, |(f, _)| Json::Str(format!("migrations/{f}")))));
        out.push(("notes".into(), Json::Arr(plan.notes.iter().map(|s| Json::Str(s.clone())).collect())));
        out.push(("reach".into(), x.json()));
    }
    // The steps the adopter is left with: only what the app does not have yet.
    let next: Vec<String> = match (&found, &decided) {
        (Some(c), Some((r, _, _, params))) => steps_for(&c.manifest, &r.files, &|text| params.expand(text), root).lines(name),
        (Some(c), None) => steps_for(&c.manifest, &BTreeMap::new(), &|text| text.to_string(), root).lines(name),
        _ => Vec::new(),
    };
    let finish = |d: &Diags, mut out: Vec<(String, Json)>, added: bool, code: i32| {
        out.push(("problems".into(), Json::Arr(d.list.iter().map(diag_json).collect())));
        out.push(("added".into(), Json::Bool(added)));
        out.push(("next".into(), Json::Arr(next.iter().map(|s| Json::Str(s.clone())).collect())));
        out.push(("ms".into(), Json::Int(started.elapsed().as_millis() as i64)));
        if a.json {
            println!("{}", Json::Obj(out).to_text());
        } else {
            d.print(false);
        }
        code
    };
    let (Some(c), Some((r, _, plan, params)), true) = (&found, &decided, d.ok()) else {
        if !a.json {
            eprintln!("kumi add: `{name}` was not added: {} problem{} · nothing was written", d.list.len(), plural(d.list.len()));
        }
        return finish(&d, out, false, 1);
    };
    if a.dry_run {
        if !a.json {
            println!(
                "kumi add: dry run · nothing was written, and nothing was verified yet: `kumi add {name}` checks and tests the app with the component in a copy before it writes"
            );
        }
        return finish(&d, out, false, 0);
    }
    // Verify in a copy.
    let staged = match stage(&app, "add").and_then(|dir| apply(&dir, &app, plan).map(|()| dir)) {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let proof = verify(&staged, name, a.json, &mut d);
    out.push((
        "verify".into(),
        Json::Obj(vec![
            ("ok".into(), Json::Bool(proof.stopped.is_none())),
            ("scripts".into(), Json::Int(proof.scripts as i64)),
            ("shards".into(), Json::Int(proof.shards as i64)),
            ("shards_verified".into(), Json::Int(proof.shards_verified as i64)),
            ("shards_known".into(), Json::Int(proof.shards_known as i64)),
            ("tests_passed".into(), Json::Int(proof.tests_passed as i64)),
        ]),
    ));
    if !d.ok() {
        if !a.json {
            eprintln!("kumi add: `{name}` was not added: the app with the component in it does not pass · the app was not touched");
        }
        return finish(&d, out, false, 1);
    }
    if !a.json {
        println!(
            "  verified in a copy: {} scripts in {} shards · {} shard{} compiled and tested now, {} known already · {} tests on record",
            proof.scripts,
            proof.shards,
            proof.shards_verified,
            plural(proof.shards_verified),
            proof.shards_known,
            proof.tests_passed
        );
    }
    // Look once more, then write.
    match app_view(root) {
        Ok(now) if now.schema == app.schema && now.seed == app.seed && now.migrations == app.migrations => {}
        _ => d.fix(
            "E057",
            &app.schema_file,
            "the app's schema, seed or migrations changed while the copy was being verified",
            "add again: what was verified is no longer what would be written",
        ),
    }
    for path in plan.writes.keys().filter(|p| root.join(p).exists()) {
        d.fix("E057", path, "the file appeared while the copy was being verified", "add again: it is looked at afresh");
    }
    if !d.ok() {
        if !a.json {
            eprintln!("kumi add: `{name}` was not added · nothing was written");
        }
        return finish(&d, out, false, 1);
    }
    let mut lock = lock;
    lock.insert(
        name.clone(),
        Entry {
            version: c.manifest.version,
            source: c.source.to_string(),
            database: app.database.name().to_string(),
            layout: c.manifest.layout.as_ref().map(|l| a.layout.clone().unwrap_or_else(|| l.clone())),
            migration: plan.migration.as_ref().map(|(f, _)| f.clone()),
            component: (name != component).then(|| component.clone()),
            origin: c.origin.clone(),
            params: params.clone(),
            files: r.hashes(),
        },
    );
    let written = apply(root, &app, plan)
        .and_then(|()| c.files.iter().try_for_each(|(path, bytes)| write_file(&root.join(REFERENCE).join(name), path, bytes)))
        .and_then(|()| write_file(root, LOCK, lock_text(&lock).as_bytes()));
    if let Err(e) = written {
        eprintln!(
            "kumi: {e}\n  the app may hold part of the component: `git status` shows what was written, `git checkout . && git clean -fd scripts {REFERENCE}` takes it back"
        );
        return 2;
    }
    if !a.json {
        println!(
            "kumi add: ok · `{name}` {} is in the app · {} file{} written · the copy it was made from is {REFERENCE}/{name}/ · {LOCK} records it · nothing was committed · total {} ms",
            c.manifest.version,
            plan.writes.len(),
            plural(plan.writes.len()),
            started.elapsed().as_millis()
        );
        if !a.quiet_next {
            println!("next:");
            for (i, step) in next.iter().enumerate() {
                println!("  {}. {step}", i + 1);
            }
        }
    }
    finish(&d, out, true, 0)
}

// ---------------------------------------------------------------------------------------
// Status and update
// ---------------------------------------------------------------------------------------

/// The component as it was when it was added: the folder kept under `components/<name>/`.
fn reference(root: &Path, name: &str, d: &mut Diags) -> Option<Component> {
    let dir = root.join(REFERENCE).join(name);
    let at = format!("{REFERENCE}/{name}");
    let gone = "it is the copy the component was added from, and what a newer version is compared with: take it back from git (`git checkout -- components`)";
    if !dir.join("component.toml").exists() {
        d.fix("E057", &at, format!("{LOCK} names the component `{name}`, and its reference copy is not there"), gone);
        return None;
    }
    let files = match folder(&dir) {
        Ok(f) => f,
        Err(e) => {
            d.fix("E057", &at, format!("the reference copy cannot be read: {e}"), gone);
            return None;
        }
    };
    let manifest = manifest_of(&files, d)?;
    Some(Component { manifest, files, source: "reference", origin: None })
}

fn database_of(name: &str) -> Database {
    if name == "postgres" { Database::Postgres } else { Database::Sqlite }
}

/// The files of the reference copy that are not as the lock recorded them.
fn reference_drift(base: &Resolved, entry: &Entry) -> Vec<String> {
    let now = base.hashes();
    let mut out: Vec<String> = entry.files.iter().filter(|(path, h)| now.get(*path) != Some(*h)).map(|(p, _)| p.clone()).collect();
    out.extend(now.keys().filter(|p| !entry.files.contains_key(*p)).cloned());
    out
}

/// A statement as a line of a message.
fn shown(statement: &str) -> String {
    if statement.chars().count() > 160 { format!("{}...", statement.chars().take(160).collect::<String>()) } else { statement.to_string() }
}

pub struct ComponentArgs {
    /// `status [name]` or `update <name>`.
    pub rest: Vec<String>,
    pub from: Option<PathBuf>,
    /// `--keep <path>`: files of the app that already hold what upstream changed.
    pub keep: Vec<String>,
    pub dry_run: bool,
    pub json: bool,
}

const USAGE: &str = "usage: kumi component <command>
  list              list every first-party component this kumi carries (--json)
  add <name>        copy a component into the app as code the app owns (alias for `kumi add`;
                    --from <folder>, --dry-run, --json)
  status [name]     what the app changed in each component since it was copied, and whether
                    this kumi (or --from <folder>) has a newer version
  update <name>     bring a newer version in: a three-way merge between what was copied,
                    the newer version and the app's files, checked and tested in a copy first.
                    A file both changed is refused, with both versions written out;
                    --keep <path> says the app's version already holds upstream's change.
                    --from <folder>, --dry-run, --json
  remove <name>     remove a component's scripts, partials, static files, reference copy and
                    lock entry (keeps schema.sql, seed.sql and migrations intact).
                    --dry-run, --json";

/// `kumi component list|add|status|update|remove`.
pub fn command(root: &Path, a: &ComponentArgs) -> i32 {
    match a.rest.first().map(String::as_str) {
        Some("list") => list(a.json),
        Some("add") => add(
            root,
            &AddArgs {
                name: a.rest.get(1).cloned(),
                as_name: None,
                set: Vec::new(),
                from: a.from.clone(),
                layout: None,
                dry_run: a.dry_run,
                json: a.json,
                quiet_next: false,
            },
        ),
        Some("status") => status(root, a),
        Some("update") => update(root, a),
        Some("remove") => remove(root, a),
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

fn remove(root: &Path, a: &ComponentArgs) -> i32 {
    let Some(name) = a.rest.get(1).map(String::as_str) else {
        eprintln!("usage: kumi component remove <name> [--dry-run] [--json]");
        return 2;
    };
    let (app, mut lock) = match (app_view(root), read_lock(root)) {
        (Ok(app), Ok(lock)) => (app, lock),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let Some(entry) = lock.get(name).cloned() else {
        let have: Vec<&str> = lock.keys().map(String::as_str).collect();
        if have.is_empty() {
            eprintln!("kumi component remove: `{name}` is not in {LOCK} (this app has no components recorded)");
        } else {
            eprintln!("kumi component remove: `{name}` is not in {LOCK} (installed: {})", have.join(", "));
        }
        return 1;
    };
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for rel in entry.files.keys() {
        let shared = rel == &app.schema_file || app.seed_file.as_deref() == Some(rel.as_str()) || rel == "kumi.toml" || rel.starts_with("migrations/");
        if shared {
            kept.push(rel.clone());
        } else {
            removed.push(rel.clone());
        }
    }
    if a.dry_run {
        if a.json {
            let mut s = String::from("{\"ok\":true,\"dry_run\":true,\"component\":");
            kumi_rt::json::str_into(&mut s, name);
            s.push_str(",\"remove\":[");
            for (i, f) in removed.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                kumi_rt::json::str_into(&mut s, f);
            }
            s.push_str("],\"kept\":[");
            for (i, f) in kept.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                kumi_rt::json::str_into(&mut s, f);
            }
            s.push_str("]}");
            println!("{s}");
        } else {
            println!("kumi component remove: dry run · `{name}` would remove {} file(s) and {REFERENCE}/{name}/", removed.len());
            for f in &removed {
                println!("  remove {f}");
            }
            if !kept.is_empty() {
                println!("  kept intact (shared): {}", kept.join(", "));
            }
        }
        return 0;
    }
    let mut actually_removed = Vec::new();
    for rel in &removed {
        let path = root.join(rel);
        if path.is_file() {
            if let Err(e) = std::fs::remove_file(&path) {
                eprintln!("kumi component remove: {}: {e}", path.display());
                return 1;
            }
            actually_removed.push(rel.clone());
            let mut cur = path.parent();
            while let Some(dir) = cur {
                if dir == root {
                    break;
                }
                let empty = std::fs::read_dir(dir).ok().is_some_and(|mut it| it.next().is_none());
                if empty {
                    let _ = std::fs::remove_dir(dir);
                    cur = dir.parent();
                } else {
                    break;
                }
            }
        }
    }
    let ref_dir = root.join(REFERENCE).join(name);
    if ref_dir.is_dir() {
        let _ = std::fs::remove_dir_all(&ref_dir);
    }
    let ref_root = root.join(REFERENCE);
    if ref_root.is_dir() && std::fs::read_dir(&ref_root).ok().is_some_and(|mut it| it.next().is_none()) {
        let _ = std::fs::remove_dir(&ref_root);
    }
    lock.remove(name);
    if lock.is_empty() {
        let _ = std::fs::remove_file(root.join(LOCK));
    } else if let Err(e) = write_file(root, LOCK, lock_text(&lock).as_bytes()) {
        eprintln!("kumi component remove: {e}");
        return 1;
    }
    if a.json {
        let mut s = String::from("{\"ok\":true,\"component\":");
        kumi_rt::json::str_into(&mut s, name);
        s.push_str(",\"removed\":[");
        for (i, f) in actually_removed.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            kumi_rt::json::str_into(&mut s, f);
        }
        s.push_str("],\"kept\":[");
        for (i, f) in kept.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            kumi_rt::json::str_into(&mut s, f);
        }
        s.push_str("]}");
        println!("{s}");
    } else {
        println!("kumi component remove: ok · removed `{name}` ({} file(s), {REFERENCE}/{name}/, and its {LOCK} entry)", actually_removed.len());
        if !kept.is_empty() {
            println!("  kept intact (shared): {} (drop unused tables with a migration if desired)", kept.join(", "));
        }
    }
    0
}

/// The newer version of a component, as far as this kumi can see one.
fn upstream(name: &str, entry: &Entry, from: Option<&Path>, d: &mut Diags) -> Option<Component> {
    match (from, entry.source.as_str(), recorded_address(entry)) {
        (Some(_), _, _) | (None, "kumi", _) => find(name, from, d),
        // From a repository: the address the lock recorded, at the ref that was asked for then.
        (None, "git", Some(address)) => find(name, Some(&address), d),
        _ => None,
    }
}

/// `--from` as it was when a component came from a git repository: `<address>[#<ref>]`.
fn recorded_address(entry: &Entry) -> Option<PathBuf> {
    let o = entry.origin.as_ref()?;
    Some(PathBuf::from(match &o.reference {
        Some(r) => format!("{}#{r}", o.url),
        None => o.url.clone(),
    }))
}

fn status(root: &Path, a: &ComponentArgs) -> i32 {
    let (app, lock) = match (app_view(root), read_lock(root)) {
        (Ok(app), Ok(lock)) => (app, lock),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let only = a.rest.get(1);
    if let Some(name) = only.filter(|n| !lock.contains_key(*n)) {
        let mut d = Diags::default();
        d.fix(
            "E057",
            LOCK,
            format!("the app has no component `{name}`"),
            format!(
                "`kumi add {name}` adds it; {LOCK} lists the ones the app has ({})",
                if lock.is_empty() { "none".to_string() } else { lock.keys().cloned().collect::<Vec<_>>().join(", ") }
            ),
        );
        d.print(a.json);
        return 1;
    }
    let mut rows = Vec::new();
    if lock.is_empty() && !a.json {
        println!("this app has no components; `kumi components` lists what can be added");
    }
    for (name, entry) in lock.iter().filter(|(n, _)| only.is_none_or(|o| o == *n)) {
        let mut d = Diags::default();
        let (mut changed, mut removed, mut same) = (Vec::new(), Vec::new(), 0usize);
        for (path, recorded) in entry.files.iter().filter(|(p, _)| p.contains('/')) {
            match std::fs::read(root.join(path)) {
                Ok(bytes) if hash(&bytes) == *recorded => same += 1,
                Ok(_) => changed.push(path.clone()),
                Err(_) => removed.push(path.clone()),
            }
        }
        // The schema: which of its statements still stand in the app's file as they were copied.
        let base = reference(root, name, &mut d).map(|c| entry.params.fill(resolve(&c, database_of(&entry.database), entry.layout.as_deref(), &mut d)));
        let drift = base.as_ref().map(|b| reference_drift(b, entry));
        let app_statements = land::statements(&app.schema).0;
        let (mut standing, mut altered) = (0usize, Vec::new());
        for st in base.iter().flat_map(|b| land::statements(&b.schema).0) {
            match app_statements.iter().any(|x| x.norm == st.norm) {
                true => standing += 1,
                false => altered.push(land::object_of(&st.norm).map_or_else(|| shown(&st.norm), |(o, _)| o.replace(':', " "))),
            }
        }
        let newer = upstream(entry.component.as_deref().unwrap_or(name), entry, a.from.as_deref(), &mut Diags::default()).map(|c| c.manifest.version);
        let list = |v: &[String]| Json::Arr(v.iter().map(|s| Json::Str(s.clone())).collect());
        rows.push(Json::Obj(vec![
            ("component".into(), Json::Str(name.clone())),
            ("version".into(), Json::Int(i64::from(entry.version))),
            ("source".into(), Json::Str(entry.source.clone())),
            ("available".into(), newer.map_or(Json::Null, |v| Json::Int(i64::from(v)))),
            ("update".into(), Json::Bool(newer.is_some_and(|v| v > entry.version))),
            ("files_as_copied".into(), Json::Int(same as i64)),
            ("files_changed".into(), list(&changed)),
            ("files_removed".into(), list(&removed)),
            ("schema_as_copied".into(), Json::Int(standing as i64)),
            ("schema_changed".into(), list(&altered)),
            ("reference_intact".into(), Json::Bool(drift.as_ref().is_some_and(|x| x.is_empty()))),
        ]));
        if a.json {
            continue;
        }
        let origin = match (entry.source.as_str(), &entry.origin) {
            ("kumi", _) => "first-party".to_string(),
            (_, Some(o)) => format!("from {} at {}", o.url, o.commit.get(..10).unwrap_or(&o.commit)),
            _ => "from a folder".to_string(),
        };
        let about = match newer {
            Some(v) if v > entry.version => format!("version {v} is available: `kumi component update {name}`"),
            Some(_) => "up to date".to_string(),
            None if entry.origin.is_some() => "its repository could not be reached to compare".to_string(),
            None => "added from a folder: `--from <folder>` compares it with the version there".to_string(),
        };
        println!("{name} {} ({origin}) · {about}", entry.version);
        let named = |v: &[String]| if v.is_empty() { String::new() } else { format!(" ({})", land::short_list(v.iter(), 8)) };
        println!("  files: {same} as copied · {} changed in the app{} · {} removed{}", changed.len(), named(&changed), removed.len(), named(&removed));
        if standing + altered.len() > 0 {
            println!("  schema: {standing} statement{} as copied · {} changed or removed in the app{}", plural(standing), altered.len(), named(&altered));
        }
        match &drift {
            Some(x) if x.is_empty() => println!("  reference copy ({REFERENCE}/{name}/): as it was added"),
            Some(x) => println!(
                "  reference copy ({REFERENCE}/{name}/): edited since it was added ({}). It is what a newer version is compared with: take it back from git before updating",
                land::short_list(x.iter(), 6)
            ),
            None => d.print(false),
        }
    }
    if a.json {
        println!("{}", Json::Arr(rows).to_text());
    }
    0
}

/// One file as it was copied, as the app has it, and as upstream has it now: each absent when there is none.
type Versions = [Option<Vec<u8>>; 3];

/// One file's part in an update.
enum Move {
    /// Upstream's bytes replace the app's (which were as copied), or are new.
    Take(Vec<u8>),
    /// Upstream removed the file and the app had not changed it.
    Remove,
}

fn update(root: &Path, a: &ComponentArgs) -> i32 {
    let started = Instant::now();
    let Some(name) = a.rest.get(1) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let (app, mut lock) = match (app_view(root), read_lock(root)) {
        (Ok(app), Ok(lock)) => (app, lock),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    let mut d = Diags::default();
    let mut out: Vec<(String, Json)> = vec![("component".into(), Json::Str(name.clone())), ("dry_run".into(), Json::Bool(a.dry_run))];
    let finish = |d: &Diags, mut out: Vec<(String, Json)>, updated: bool, code: i32| {
        out.push(("problems".into(), Json::Arr(d.list.iter().map(diag_json).collect())));
        out.push(("updated".into(), Json::Bool(updated)));
        out.push(("ms".into(), Json::Int(started.elapsed().as_millis() as i64)));
        if a.json {
            println!("{}", Json::Obj(out).to_text());
        } else {
            d.print(false);
            if code != 0 {
                eprintln!("kumi component update: `{name}` was not updated · the app was not touched");
            }
        }
        code
    };
    let Some(entry) = lock.get(name).cloned() else {
        d.fix(
            "E057",
            LOCK,
            format!("the app has no component `{name}`"),
            format!("`kumi add {name}` adds it; `kumi component status` lists the ones the app has"),
        );
        return finish(&d, out, false, 1);
    };
    out.push(("from_version".into(), Json::Int(i64::from(entry.version))));
    let db = database_of(&entry.database);
    // What was copied, and that it still is what was copied.
    let Some(old) = reference(root, name, &mut d) else { return finish(&d, out, false, 1) };
    let base = entry.params.fill(resolve(&old, db, entry.layout.as_deref(), &mut d));
    let drift = reference_drift(&base, &entry);
    if !drift.is_empty() {
        d.fix(
            "E057",
            &format!("{REFERENCE}/{name}"),
            format!(
                "the reference copy was edited since the component was added ({}), so it is no longer what the app's files were copied from",
                land::short_list(drift.iter(), 6)
            ),
            format!("take it back from git (`git checkout -- {REFERENCE}/{name}`); changes belong in the app's own files, not there"),
        );
    }
    // The newer version.
    let newer = match (a.from.as_deref(), entry.source.as_str()) {
        (None, "path") => {
            d.fix(
                "E057",
                LOCK,
                format!("`{name}` was added from a folder, and this kumi does not know where that is now"),
                format!("name it: `kumi component update {name} --from <folder>`"),
            );
            None
        }
        (None, "git") => match recorded_address(&entry) {
            Some(address) => find(entry.component.as_deref().unwrap_or(name), Some(&address), &mut d),
            None => None,
        },
        (from, _) => find(entry.component.as_deref().unwrap_or(name), from, &mut d),
    };
    let Some(new) = newer.filter(|_| d.ok()) else { return finish(&d, out, false, 1) };
    out.push(("to_version".into(), Json::Int(i64::from(new.manifest.version))));
    if new.manifest.version <= entry.version {
        if new.manifest.version < entry.version {
            d.fix(
                "E057",
                "component.toml",
                format!("the app has `{name}` at version {}, and what was found is version {}, an older one", entry.version, new.manifest.version),
                "install a newer kumi, or name the folder that holds the newer version with --from",
            );
            return finish(&d, out, false, 1);
        }
        if !a.json {
            println!("kumi component update: `{name}` is at version {}, which is the newest there is · nothing to do", entry.version);
        }
        return finish(&d, out, false, 0);
    }
    if !new.manifest.databases.iter().any(|x| x == &entry.database) {
        d.fix(
            "E052",
            "component.toml",
            format!("version {} of `{name}` has no files for {}", new.manifest.version, entry.database),
            "stay on the version the app has; its files are the app's own and need no update to keep working",
        );
        return finish(&d, out, false, 1);
    }
    for key in new.manifest.parameters.keys().filter(|k| !entry.params.set.contains_key(*k)) {
        d.fix(
            "E058",
            "component.toml",
            format!("version {} of `{name}` has a parameter `{key}` that was not there when it was added", new.manifest.version),
            "an update copies with the parameters in the lock: add the newer version under another name (`--as`), and move your changes over",
        );
    }
    // What the lock recorded is held to the same rule as what was typed: a lock is a file
    // in a pull request, and its values go into paths and contents as they are.
    for (key, value) in &entry.params.set {
        let kind = new.manifest.parameters.get(key).map_or("word", |(kind, _)| kind.as_str());
        if let Err(rule) = value_ok(kind, value) {
            d.fix("E057", LOCK, format!("the lock records `{key}` = {value:?} for `{name}`, which is not a value that parameter ({kind}) can have"), rule);
        }
    }
    if entry.params.columns.iter().any(|(n, _)| !is_ident(n)) || entry.params.refs.iter().any(|(t, c)| !is_ident(t) || !is_ident(c)) {
        d.fix(
            "E057",
            LOCK,
            format!("the lock records columns for `{name}` that are not column names"),
            format!("take the lock back from git (`git checkout {LOCK}`)"),
        );
    }
    if !d.ok() {
        return finish(&d, out, false, 1);
    }
    // The newer version is filled in with what the lock recorded, so like is compared with like.
    let theirs = entry.params.fill(resolve(&new, db, entry.layout.as_deref().filter(|_| new.manifest.layout.is_some()), &mut d));
    filled_paths_ok(&theirs, &mut d);
    let all = all_facts(&theirs, &mut d);
    let x = reach(&theirs, &all, &app, entry.version, &mut d);
    // What the version in the app can reach, to say what is new. Its own problems are not this update's.
    let was = reach(&base, &all_facts(&base, &mut Diags::default()), &app, u32::MAX, &mut Diags::default());
    statements_allowed(&theirs, &mut d);
    for s in x.secrets().iter().filter(|s| !new.manifest.settings.contains_key(*s)) {
        d.fix(
            "E050",
            "component.toml",
            format!("the component's scripts name the secret `{s}`, and its manifest does not say what to put there"),
            format!("add under [settings]: {s} = \"what the adopter must set it to\""),
        );
    }
    expectations(&new, &all, &app, &mut d);
    for path in a.keep.iter().filter(|p| !base.files.contains_key(*p) && !theirs.files.contains_key(*p) && !["schema.sql", "seed.sql"].contains(&p.as_str())) {
        d.fix(
            "E057",
            path,
            format!("--keep names `{path}`, which is not a file of `{name}`"),
            "name a file the update refused (its path in the app), or `schema.sql` or `seed.sql` for the component's statements",
        );
    }
    if !d.ok() {
        return finish(&d, out, false, 1);
    }

    // File by file: what was copied, what upstream has now, what the app has.
    let side = root.join(".kumi").join("component-update").join(name);
    let mut moves: BTreeMap<String, Move> = BTreeMap::new();
    let (mut kept, mut conflicts): (Vec<String>, Vec<(String, Versions)>) = (Vec::new(), Vec::new());
    let paths: BTreeSet<&String> = base.files.keys().chain(theirs.files.keys()).collect();
    for path in paths {
        let (b, t) = (base.files.get(path), theirs.files.get(path));
        let o = std::fs::read(root.join(path)).ok();
        if b == t {
            continue; // upstream left it alone: the app's stays, whatever the app did with it
        }
        match (b, t, &o) {
            // New upstream, and nothing in the way (or the very same file already).
            (None, Some(t), None) => {
                moves.insert(path.clone(), Move::Take(t.clone()));
            }
            (None, Some(t), Some(o)) if o == t => {}
            (None, Some(_), Some(_)) => d.fix(
                "E053",
                path,
                format!("version {} of `{name}` brings {path}, and the app already has a file of that name", new.manifest.version),
                "rename the app's file (and what links or includes it), then update again; an update never overwrites a file it did not bring",
            ),
            // The app's is as it was copied: upstream's change is taken.
            (Some(b), Some(t), Some(o)) if o == b => {
                moves.insert(path.clone(), Move::Take(t.clone()));
            }
            (Some(b), None, Some(o)) if o == b => {
                moves.insert(path.clone(), Move::Remove);
            }
            // Both came to the same.
            (Some(_), Some(t), Some(o)) if o == t => {}
            (Some(_), None, None) => {}
            // Changed in the app and upstream: settled by hand, or said to be settled.
            _ if a.keep.contains(path) => kept.push(path.clone()),
            _ => conflicts.push((path.clone(), [b.cloned(), o, t.cloned()])),
        }
    }
    for (path, [b, o, t]) in &conflicts {
        let at = format!(".kumi/component-update/{name}/{path}");
        let what = match (o, t) {
            (None, _) => "the app removed it, and upstream changed it",
            (_, None) => "the app changed it, and upstream removed it",
            _ => "the app changed it, and upstream changed it too",
        };
        d.fix(
            "E056",
            path,
            format!("{what} (version {} to {}): the two are not merged by guess", entry.version, new.manifest.version),
            format!(
                "the three versions are side by side: {at}.base (as it was copied), {at}.yours (the app's now) and {at}.upstream (version {}). Bring upstream's change into {path} by hand (`diff {at}.base {at}.upstream` shows it), run `kumi test`, then `kumi component update {name} --keep {path}`",
                new.manifest.version
            ),
        );
        if !a.dry_run {
            for (ext, bytes) in [("base", b), ("yours", o), ("upstream", t)] {
                let file = side.join(format!("{path}.{ext}"));
                let _ = std::fs::remove_file(&file);
                if let Some(bytes) = bytes {
                    let _ = file.parent().map(std::fs::create_dir_all);
                    let _ = std::fs::write(&file, bytes);
                }
            }
        }
    }

    // The statement files: the app's file, without what upstream removed, with what upstream
    // redefined in its place, with what upstream added at the end.
    let mut plan = Plan::default();
    let merge = |what: &str, base_text: &str, new_text: &str, app_text: Option<&str>, app_file: &str, d: &mut Diags| -> Option<String> {
        let app_text = app_text?;
        let (b, t, o) = (land::statements(base_text).0, land::statements(new_text).0, land::statements(app_text).0);
        // The same statements (comments and spacing aside): upstream did not change them.
        if b.iter().map(|st| &st.norm).eq(t.iter().map(|st| &st.norm)) {
            return None;
        }
        let has = |list: &[land::Stmt], n: &str| list.iter().any(|st| st.norm == n);
        let head = |n: &str| land::object_of(n).map(|(o, _)| o);
        // A statement of the copy that upstream changed or dropped, and that the app no longer has as it was.
        let both: Vec<&land::Stmt> = b.iter().filter(|st| !has(&t, &st.norm) && !has(&o, &st.norm)).collect();
        let settled = a.keep.iter().any(|k| k == what);
        for st in both.iter().filter(|_| !settled) {
            let same_head =
                |list: &[land::Stmt]| head(&st.norm).and_then(|h| list.iter().find(|x| head(&x.norm).as_deref() == Some(h.as_str())).map(|x| shown(&x.norm)));
            d.fix(
                "E056",
                app_file,
                format!(
                    "a statement of `{name}` was changed in the app and upstream (version {} to {}). As it was copied: {} · the app's now: {} · upstream's now: {}",
                    entry.version,
                    new.manifest.version,
                    shown(&st.norm),
                    same_head(&o).unwrap_or_else(|| "(gone)".to_string()),
                    same_head(&t).unwrap_or_else(|| "(gone)".to_string())
                ),
                format!("write the one statement both need into {app_file} (and a migration for it), run `kumi test`, then `kumi component update {name} --keep {what}`: the rest of the update is then applied and this statement is left as you wrote it"),
            );
        }
        // Statements settled by hand are taken out of upstream's change: upstream's file as if
        // it still held them as they were copied.
        let mut adjusted = String::new();
        let replaced: BTreeSet<String> = both.iter().filter_map(|st| head(&st.norm)).collect();
        // A statement without a name (a seed row) has no counterpart to find: once the file
        // is said to be settled, upstream's new nameless statements are not added to it.
        let nameless = settled && both.iter().any(|st| head(&st.norm).is_none());
        for st in t.iter().filter(|st| !(nameless && head(&st.norm).is_none() && !has(&b, &st.norm))) {
            match head(&st.norm).filter(|h| settled && replaced.contains(h) && !has(&b, &st.norm)) {
                Some(h) => adjusted.push_str(&both.iter().find(|x| head(&x.norm).as_deref() == Some(h.as_str())).map(|x| x.raw.clone()).unwrap_or_default()),
                None => adjusted.push_str(&st.raw),
            }
        }
        if settled {
            for st in both.iter().filter(|st| head(&st.norm).is_none_or(|h| !t.iter().any(|x| head(&x.norm).as_deref() == Some(h.as_str())))) {
                adjusted.push_str(&st.raw);
            }
        }
        // What upstream adds must not be there under another owner.
        let mine: BTreeSet<String> = b.iter().filter_map(|st| head(&st.norm)).collect();
        for st in t.iter().filter(|st| !has(&b, &st.norm) && !has(&o, &st.norm)) {
            if let Some(h) = head(&st.norm).filter(|h| !mine.contains(h) && o.iter().any(|x| head(&x.norm).as_deref() == Some(h.as_str()))) {
                d.fix(
                    "E053",
                    app_file,
                    format!(
                        "version {} of `{name}` defines the {}`, and {app_file} already defines one of that name",
                        new.manifest.version,
                        h.replace(':', " `")
                    ),
                    "rename the app's (with a migration), then update again",
                );
            }
        }
        let merged = land::merge_statements(base_text, &adjusted, app_text);
        (merged != app_text).then_some(merged)
    };
    // Upstream's statements carry the same mark `add` gives them, so one that takes the place
    // of an older definition stands under it as the older one did.
    let with_mark = |what: &str, text: &str| if text.trim().is_empty() { String::new() } else { marked(&new, what, text) };
    plan.schema = merge("schema.sql", &base.schema, &with_mark("Tables", &theirs.schema), Some(&app.schema), &app.schema_file, &mut d);
    plan.seed = merge(
        "seed.sql",
        &base.seed,
        &with_mark("Development rows", &theirs.seed),
        app.seed.as_deref(),
        app.seed_file.as_deref().unwrap_or("seed.sql"),
        &mut d,
    );
    for (path, m) in &moves {
        match m {
            Move::Take(bytes) => {
                plan.writes.insert(path.clone(), bytes.clone());
            }
            Move::Remove => plan.removes.push(path.clone()),
        }
    }
    let untouched: Vec<String> = base
        .files
        .keys()
        .filter(|p| base.files.get(*p) == theirs.files.get(*p) && std::fs::read(root.join(p)).ok().as_ref() != base.files.get(*p))
        .cloned()
        .collect();
    let list = |v: &mut dyn Iterator<Item = &String>| Json::Arr(v.map(|s| Json::Str(s.clone())).collect());
    out.push(("files_updated".into(), list(&mut plan.writes.keys())));
    out.push(("files_removed".into(), list(&mut plan.removes.iter())));
    out.push(("files_kept".into(), list(&mut kept.iter().chain(&untouched))));
    out.push(("schema_changes".into(), Json::Bool(plan.schema.is_some())));
    if !a.json {
        println!("kumi component update: `{name}` {} to {} in `{}`", entry.version, new.manifest.version, app.name);
        for (verb, paths) in [("takes upstream's", plan.writes.keys().cloned().collect::<Vec<_>>()), ("removes", plan.removes.clone())] {
            if !paths.is_empty() {
                println!("  {verb} {} file{}: {}", paths.len(), plural(paths.len()), land::short_list(paths.iter(), 8));
            }
        }
        if !untouched.is_empty() {
            println!(
                "  keeps the app's changes to {} file{} upstream did not touch: {}",
                untouched.len(),
                plural(untouched.len()),
                land::short_list(untouched.iter(), 8)
            );
        }
        if !kept.is_empty() {
            println!("  keeps the app's version, as told (--keep): {}", land::short_list(kept.iter(), 8));
        }
        if plan.schema.is_some() {
            println!("  changes the component's statements in {}", app.schema_file);
        }
        // From a repository: which commit the files were, and which they become.
        if let Some(o) = &new.origin {
            let was = entry.origin.as_ref().map_or("a folder".to_string(), |e| format!("commit {}", e.commit));
            println!("  from {}: {was} to commit {}", o.url, o.commit);
        }
    }
    // What the new version can reach, and what of that the version in the app could not: an
    // update is new code, and it may send a secret the app already set to another server.
    let (old_lines, old_scripts) = (was.lines(), was.script_lines());
    let now_lines: Vec<(bool, String)> =
        x.script_lines().into_iter().map(|l| (!old_scripts.contains(&l), l)).chain(x.lines().into_iter().map(|l| (!old_lines.contains(&l), l))).collect();
    out.push(("reach".into(), x.json()));
    out.push(("reach_new".into(), Json::Arr(now_lines.iter().filter(|(new, _)| *new).map(|(_, l)| Json::Str(l.clone())).collect())));
    if !a.json {
        println!("  what version {} can reach, by its scripts' specs (new: what version {} could not):", new.manifest.version, entry.version);
        for (new, line) in &now_lines {
            println!("    {}{line}", if *new { "new: " } else { "" });
        }
    }
    if !d.ok() {
        return finish(&d, out, false, 1);
    }
    if a.dry_run {
        if !a.json {
            println!("kumi component update: dry run · nothing was written, and nothing was verified yet");
        }
        return finish(&d, out, false, 0);
    }

    // In a copy first. A changed schema becomes the app's next migration there: the
    // component's own steps for the versions passed, or what `kumi migrate new` writes.
    let staged = match stage(&app, "update").and_then(|dir| apply(&dir, &app, &plan).map(|()| dir)) {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("kumi: {e}");
            return 2;
        }
    };
    if let (Some(existing), true) = (&app.migrations, plan.schema.is_some()) {
        let word = format!("update_{}_to_{}", name.replace('-', "_"), new.manifest.version);
        let steps: Vec<&String> = theirs.steps.range(entry.version + 1..=new.manifest.version).map(|(_, text)| text).collect();
        let written = match steps.is_empty() {
            false => Ok((
                next_migration(existing, &word),
                format!(
                    "-- `{name}` from version {} to {}: the component's own steps.\n{}\n",
                    entry.version,
                    new.manifest.version,
                    steps.iter().map(|s| s.trim()).collect::<Vec<_>>().join("\n\n")
                ),
            )),
            true => crate::migrate::drafted(&staged, &word).map(|(file, text, _)| (file, text)),
        };
        match written.and_then(|(file, text)| write_file(&staged, &format!("migrations/{file}"), text.as_bytes()).map(|()| (file, text))) {
            Ok(m) => plan.migration = Some(m),
            Err(e) => {
                eprintln!("kumi: the migration for the changed schema could not be written: {e}");
                return 2;
            }
        }
    }
    out.push(("migration".into(), plan.migration.as_ref().map_or(Json::Null, |(f, _)| Json::Str(format!("migrations/{f}")))));
    let proof = verify(&staged, name, a.json, &mut d);
    out.push((
        "verify".into(),
        Json::Obj(vec![
            ("ok".into(), Json::Bool(proof.stopped.is_none())),
            ("scripts".into(), Json::Int(proof.scripts as i64)),
            ("tests_passed".into(), Json::Int(proof.tests_passed as i64)),
        ]),
    ));
    if !d.ok() {
        return finish(&d, out, false, 1);
    }
    match app_view(root) {
        Ok(now) if now.schema == app.schema && now.seed == app.seed && now.migrations == app.migrations => {}
        _ => {
            d.fix(
                "E057",
                &app.schema_file,
                "the app's schema, seed or migrations changed while the copy was being verified",
                "update again: what was verified is no longer what would be written",
            );
            return finish(&d, out, false, 1);
        }
    }
    // Write: the app's files, the new reference copy in place of the old, the lock.
    let mut after = entry.clone();
    after.version = new.manifest.version;
    after.files = theirs.hashes();
    if new.origin.is_some() {
        after.origin = new.origin.clone();
    }
    lock.insert(name.clone(), after);
    let reference_dir = root.join(REFERENCE).join(name);
    let written = apply(root, &app, &plan)
        .and_then(|()| std::fs::remove_dir_all(&reference_dir).map_err(|e| format!("{}: {e}", reference_dir.display())))
        .and_then(|()| new.files.iter().try_for_each(|(path, bytes)| write_file(&reference_dir, path, bytes)))
        .and_then(|()| write_file(root, LOCK, lock_text(&lock).as_bytes()));
    if let Err(e) = written {
        eprintln!(
            "kumi: {e}\n  the app may hold part of the update: `git status` shows what was written, `git checkout . && git clean -fd scripts {REFERENCE}` takes it back"
        );
        return 2;
    }
    let _ = std::fs::remove_dir_all(&side);
    if !a.json {
        if let Some((file, _)) = &plan.migration {
            println!("  adds migrations/{file}");
        }
        println!("  verified in a copy: {} scripts in {} shards · {} tests on record", proof.scripts, proof.shards, proof.tests_passed);
        println!(
            "kumi component update: ok · `{name}` is at version {} · {} file{} written · {REFERENCE}/{name}/ and {LOCK} are the new version's · nothing was committed · total {} ms",
            new.manifest.version,
            plan.writes.len(),
            plural(plan.writes.len()),
            started.elapsed().as_millis()
        );
        let fresh: Vec<String> = new
            .manifest
            .settings
            .iter()
            .filter(|(k, _)| !old.manifest.settings.contains_key(*k))
            .map(|(k, what)| format!("set {k} in the server's environment: {what}"))
            .collect();
        let told: Vec<&String> = new.manifest.next.iter().filter(|n| !old.manifest.next.contains(n)).collect();
        if !fresh.is_empty() || !told.is_empty() {
            println!("next:");
            for (i, step) in fresh.iter().chain(told).enumerate() {
                println!("  {}. {step}", i + 1);
            }
        }
    }
    finish(&d, out, true, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_told_from_a_folder_and_shown_without_its_credentials() {
        assert_eq!(git_address("https://example.com/a/b.git"), Some(("https://example.com/a/b.git", None)));
        assert_eq!(git_address("https://example.com/a/b.git#v1.2"), Some(("https://example.com/a/b.git", Some("v1.2"))));
        assert_eq!(git_address("git@example.com:a/b.git#main"), Some(("git@example.com:a/b.git", Some("main"))));
        assert_eq!(git_address("ssh://git@example.com/a/b"), Some(("ssh://git@example.com/a/b", None)));
        assert_eq!(git_address("file:///srv/git/b"), Some(("file:///srv/git/b", None)));
        // A folder, also one with an odd name; and transports that run a program.
        for folder in ["../components", "/srv/components", "components#1", "git@nowhere", "ext::sh -c x", "http://example.com/a.git", "-https://x"] {
            assert_eq!(git_address(folder), None, "{folder}");
        }
        assert_eq!(without_credentials("https://ada:s3cret@example.com/a/b.git"), "https://example.com/a/b.git");
        assert_eq!(without_credentials("https://token@example.com/a/b.git"), "https://example.com/a/b.git");
        assert_eq!(without_credentials("https://example.com/a/b.git"), "https://example.com/a/b.git");
        assert_eq!(without_credentials("https://example.com"), "https://example.com");
        assert_eq!(without_credentials("file:///srv/git/b"), "file:///srv/git/b");
        // The user of an ssh address is how the server is reached, and no secret.
        assert_eq!(without_credentials("ssh://git@example.com/a/b"), "ssh://git@example.com/a/b");
        assert_eq!(without_credentials("git@example.com:a/b.git"), "git@example.com:a/b.git");
    }

    /// Whatever is handed to git is no option and holds no space: for text made of the
    /// pieces an option, a second argument or another transport would need.
    #[test]
    fn nothing_git_could_take_for_an_option_is_fetched() {
        for bad in ["-x", "--upload-pack=x", "", "a b", "a\tb", "a\nb", "v1;x", "v1$(x)", "a..b~1", "x\u{0}"] {
            assert!(fetchable("https://example.com/a.git", Some(bad)).is_err(), "{bad:?}");
        }
        for good in ["main", "v1.2.0", "feature/x-1", "0123456789abcdef0123456789abcdef01234567"] {
            assert!(fetchable("https://example.com/a.git", Some(good)).is_ok(), "{good}");
        }
        for bad in ["ssh://-oProxyCommand=x/a", "ssh://git@-oProxyCommand=x/a", "https://example.com/a b", "https://example.com/a\nb", "git@-x:a/b"] {
            assert!(fetchable(bad, None).is_err(), "{bad:?}");
        }
        let pieces = [
            "-", "--", "-o", "=", " ", "\t", "\n", "\u{0}", "a", "B", "9", "/", ".", "@", ":", "#", "x.git", "https://", "ssh://", "file://", "git@", "ext::",
            "$(", ";",
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            let text: String = (0..1 + next() % 6).map(|_| pieces[(next() % pieces.len() as u64) as usize]).collect();
            let Some((url, reference)) = git_address(&text) else { continue };
            if fetchable(url, reference).is_err() {
                continue;
            }
            for part in [Some(url), reference].into_iter().flatten() {
                assert!(!part.starts_with('-') && !part.chars().any(|c| c.is_whitespace() || c.is_control()), "{text:?} was let through");
            }
            assert!(["https://", "ssh://", "file://", "git@"].iter().any(|p| url.starts_with(p)), "{text:?}");
            let host = url.split_once("://").map_or(url, |(_, r)| r);
            assert!(!host.rsplit_once('@').map_or(host, |(_, h)| h).starts_with('-'), "{text:?}");
        }
    }

    #[test]
    fn a_component_name_is_a_word_with_hyphens() {
        for good in ["api-keys", "teams", "s3", "audit-log-2"] {
            assert!(name_ok(good), "{good}");
        }
        for bad in ["", "Api", "api_keys", "-x", "x-", "../x", "a b", "9lives"] {
            assert!(!name_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_template_is_filled_column_by_column_in_the_tables_order() {
        let p = Params {
            set: [("table".to_string(), "pets".to_string())].into(),
            columns: vec![("name".into(), "text".into()), ("owner_id".into(), "shown".into()), ("age".into(), "int?".into()), ("note".into(), "text?".into())],
            refs: vec![("visits".into(), "pet_id".into()), ("pets".into(), "parent_id".into())],
        };
        let text = "SELECT id,\n  __column__,\n  1 FROM __table__\nsave(\n  input.__column:int*__,\n  &input.__column:text__,\n  input.__column:text?__.as_deref(),\n)\nread = [__ref_tables__]\n// __each_ref__\ncount(__ref_table__.__ref_column__)\n// __end__\ndone";
        assert_eq!(
            p.expand(text),
            "SELECT id,\n  name,\n  owner_id,\n  age,\n  note,\n  1 FROM pets\nsave(\n  &input.name,\n  input.age,\n  input.note.as_deref(),\n)\nread = [\"visits\"]\ncount(visits.pet_id)\ncount(pets.parent_id)\ndone"
        );
        // Without parameters a component is copied as it is, whatever it holds.
        assert_eq!(Params::default().expand("__table__ __column__"), "__table__ __column__");
        // What a column is to a form.
        for (definition, kind) in [
            ("name TEXT NOT NULL", Some("text")),
            ("note VARCHAR(40)", Some("text?")),
            ("total BIGINT NOT NULL DEFAULT 0", Some("int")),
            ("owner_id INTEGER NOT NULL REFERENCES users (id)", Some("shown")),
            ("email TEXT NOT NULL UNIQUE", Some("shown")),
            ("status TEXT NOT NULL CHECK (status IN ('a'))", Some("shown")),
            ("due DATE", None),
            ("paid BOOLEAN NOT NULL", None),
        ] {
            assert_eq!(column_kind(definition).as_deref(), kind, "{definition}");
        }
    }

    #[test]
    fn the_lock_reads_back_what_was_written() {
        let mut lock = BTreeMap::new();
        lock.insert(
            "api-keys".to_string(),
            Entry {
                version: 3,
                source: "kumi".into(),
                database: "sqlite".into(),
                layout: Some("main".into()),
                migration: Some("0004_add_api_keys.sql".into()),
                files: [("scripts/api_keys/create/spec.toml".to_string(), "ab12".to_string()), ("schema.sql".to_string(), "cd34".to_string())].into(),
                ..Default::default()
            },
        );
        // One that was told a table, under a name of its own.
        lock.insert(
            "admin-users".to_string(),
            Entry {
                version: 1,
                source: "kumi".into(),
                database: "sqlite".into(),
                component: Some("admin".into()),
                params: Params {
                    set: [("table".to_string(), "users".to_string()), ("search".to_string(), "email".to_string())].into(),
                    columns: vec![("email".into(), "shown".into()), ("name".into(), "text".into()), ("age".into(), "int?".into())],
                    refs: vec![("invoices".into(), "owner_id".into())],
                },
                files: [("scripts/admin_users/list/spec.toml".to_string(), "ef56".to_string())].into(),
                ..Default::default()
            },
        );
        lock.insert("teams".to_string(), Entry { version: 1, source: "path".into(), database: "postgres".into(), ..Default::default() });
        let dir = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-lock-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LOCK), lock_text(&lock)).unwrap();
        assert_eq!(read_lock(&dir).unwrap(), lock);
    }

    #[test]
    fn a_lock_that_names_what_add_never_writes_is_not_read() {
        let dir = crate::tmpkit::own(std::env::temp_dir().join(format!("kumi-lock-bad-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let good = "[tags]\nversion = 1\nsource = \"path\"\ndatabase = \"sqlite\"\nlayout = \"main\"\n\n[tags.files]\n\"scripts/tags/add/spec.toml\" = \"ab\"\n\"static/tags.css\" = \"cd\"\n\"schema.sql\" = \"ef\"\n";
        std::fs::write(dir.join(LOCK), good).unwrap();
        assert!(read_lock(&dir).is_ok());
        for (from, to, says) in [
            ("[tags]", "[\"../../elsewhere\"]", "cannot name a component"),
            ("[tags.files]", "[\"../../elsewhere\".files]", "cannot name a component"),
            ("layout = \"main\"", "layout = \"main\\\"\\nactor = \\\"public\"", "cannot name a layout"),
            ("\"static/tags.css\"", "\"../../../etc/passwd\"", "is not a file a component brings"),
            ("\"static/tags.css\"", "\"kumi.toml\"", "is not a file a component brings"),
        ] {
            // The second case renames only the files table: both tables are checked.
            let text = if to.ends_with(".files]") { good.replace("[tags]", "[\"../../elsewhere\"]").replace(from, to) } else { good.replace(from, to) };
            std::fs::write(dir.join(LOCK), &text).unwrap();
            let e = read_lock(&dir).unwrap_err();
            assert!(e.contains(says) && e.contains("git checkout"), "{to}: {e}");
        }
    }

    #[test]
    fn a_fresh_add_puts_the_statements_at_the_end_of_the_apps_file() {
        let app = "CREATE TABLE users (id INTEGER PRIMARY KEY);\nCREATE INDEX users_id ON users (id);\n";
        let merged = land::merge_statements("", "\n-- From a component.\nCREATE TABLE keys (id INTEGER PRIMARY KEY);\n", app);
        assert!(merged.starts_with(app), "{merged}");
        assert!(merged.ends_with("-- From a component.\nCREATE TABLE keys (id INTEGER PRIMARY KEY);\n"), "{merged}");
        assert_eq!(objects(&merged), ["table:users", "index:users_id", "table:keys"]);
    }

    #[test]
    fn the_next_migration_follows_the_apps_last_in_its_width() {
        assert_eq!(next_migration(&[], "add_x"), "0001_add_x.sql");
        assert_eq!(next_migration(&["0001_init.sql".into(), "0007_tags.sql".into()], "add_x"), "0008_add_x.sql");
        assert_eq!(next_migration(&["00012_init.sql".into()], "add_x"), "00013_add_x.sql");
    }
}
