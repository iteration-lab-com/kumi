//! `kumi mobile ios|android`: a native app project around the app's server-rendered pages.
//! Native tabs and a navigation stack per tab, pull to refresh, the session shared with the
//! typed client, links to other sites in the system browser, and one function in which a page
//! is replaced by a native screen.
//!
//! What the project is built from: the specs (every page with its route and input) and the
//! `[mobile]` table of kumi.toml:
//!
//! ```toml
//! [mobile]
//! name = "Invoicing"                 # under the icon. Default: the app's name.
//! id = "com.example.invoicing"       # bundle id and Android application id.
//! url = "https://invoicing.example"  # where the app's server is. Default: http://127.0.0.1:8080
//! mode = "choose"                    # the user picks the server; `url` only fills it in.
//! tabs = ["invoices/list", { page = "customers/list", title = "Customers", icon = "person.2" }]
//! ```
//!
//! Files under `Generated/` (iOS) and `generated/` (Android) are written again on every run.
//! Everything else is written once and belongs to the app's author from then on.
use crate::client::{self, Script};
use crate::spec::{App, Kind, Seg, camel};
use std::path::{Path, PathBuf};
use toml::Value;

mod android;
mod ios;

pub struct Tab {
    /// Index into the list of scripts.
    pub script: usize,
    pub title: String,
    /// An SF Symbol name (iOS).
    pub icon: String,
    /// Optional Android tab glyph / icon key (mapped cleanly to a crisp symbol on Android).
    pub android_icon: Option<String>,
}

pub struct Config {
    /// The name under the icon.
    pub display: String,
    /// The project, target and module name: `Invoicing`.
    pub target: String,
    /// `com.example.invoicing`
    pub id: String,
    /// Where the server is, without a trailing slash. With `choose`: what the picker starts
    /// out with, or nothing.
    pub url: String,
    /// `mode = "choose"`: the person using the app picks the server on first launch.
    pub choose: bool,
    pub tabs: Vec<Tab>,
    /// Without tabs: the page the one stack starts at.
    pub start: usize,
    pub login: Option<String>,
    /// Optional custom URL scheme for deep links (`myapp://...`).
    pub scheme: Option<String>,
    /// Optional Universal Links / Android App Links hostnames (`["app.example.com"]`).
    pub domains: Vec<String>,
    /// Optional 6-digit hex accent color (`"#2F6FED"`).
    pub accent: Option<String>,
    /// `"system"` (default), `"light"`, or `"dark"`.
    pub appearance: String,
    /// Enable push notification registration hooks.
    pub push: bool,
    /// Enable Face ID / Touch ID / biometric auth bridge.
    pub biometrics: bool,
    /// Enable live connectivity monitor and native offline banner (default `true`).
    pub offline: bool,
    /// Optional square PNG app icon path relative to app root.
    pub icon: Option<PathBuf>,
    /// Optional 6-digit hex launch/splash background color (`"#111318"`).
    pub splash_bg: Option<String>,
}

fn problem(msg: impl std::fmt::Display, fix: impl std::fmt::Display) -> String {
    format!("kumi.toml: [mobile] {msg}\n  fix: {fix}")
}

/// Text that is safe inside a project file, a property list, a manifest and a string literal alike.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.len() <= 60 && s.chars().all(|c| c.is_alphanumeric() || " -.'+!".contains(c)) && s.trim() == s
}

/// `my_app` → `My app`
fn title_of(name: &str) -> String {
    kumi_rt::http::humanize(name)
}

/// A page a tab or a first screen can show: it needs nothing from whoever opens it.
fn opens_bare(s: &Script) -> bool {
    s.spec.kind == Kind::Page
        && s.spec.file_out.is_none()
        && !s.spec.path.iter().any(|g| matches!(g, Seg::Param(_)))
        && s.spec.input.iter().all(|f| !f.required())
}

pub fn config(app: &App, list: &[Script]) -> Result<Config, String> {
    let text = std::fs::read_to_string(app.root.join("kumi.toml")).map_err(|e| format!("kumi.toml: {e}"))?;
    let all: toml::Table = text.parse().map_err(|e| format!("kumi.toml: {e}"))?;
    let empty = toml::Table::new();
    let t = match all.get("mobile") {
        None => &empty,
        Some(Value::Table(t)) => t,
        Some(_) => return Err(problem("must be a table", "write [mobile] on a line of its own, with name, id, url and tabs under it")),
    };
    const KEYS: [&str; 14] =
        ["name", "id", "url", "tabs", "scheme", "domains", "accent", "appearance", "push", "biometrics", "offline", "icon", "splash_bg", "mode"];
    if let Some(k) = t.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(problem(format!("has an unknown key `{k}`"), format!("the keys are {}", KEYS.join(", "))));
    }
    let text_of = |k: &str| match t.get(k) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(problem(format!("`{k}` must be a string"), format!("{k} = \"...\""))),
    };
    let bool_of = |k: &str, default: bool| match t.get(k) {
        None => Ok(default),
        Some(Value::Boolean(b)) => Ok(*b),
        Some(_) => Err(problem(format!("`{k}` must be true or false"), format!("{k} = true"))),
    };
    let display = text_of("name")?.unwrap_or_else(|| title_of(&app.name));
    if !plain(&display) {
        return Err(problem(format!("name `{display}` cannot be used"), "use letters, digits, spaces and - . ' + ! (at most 60 characters)"));
    }
    let id = text_of("id")?.unwrap_or_else(|| crate::spec::default_app_id(&app.name));
    let part_ok = |p: &str| p.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && p.chars().all(|c| c.is_ascii_alphanumeric());
    if id.split('.').count() < 2 || !id.split('.').all(part_ok) {
        return Err(problem(
            format!("id `{id}` cannot be used on both platforms"),
            "write it like com.yourcompany.appname: two or more parts joined by dots, each of letters and digits and starting with a letter",
        ));
    }
    let choose = match text_of("mode")?.as_deref() {
        None | Some("remote") => false,
        Some("choose") => true,
        Some(other) => {
            return Err(problem(
                format!("unknown mode `{other}`"),
                "mode is \"remote\" (one server, `url`; the default) or \"choose\" (the user picks the server)",
            ));
        }
    };
    let url = match text_of("url")? {
        Some(u) if choose => crate::desktop::server_origin::clean_origin(&u).ok_or_else(|| crate::desktop::choose_url_problem("[mobile]", &u))?,
        None if choose => String::new(),
        given => given.unwrap_or_else(|| "http://127.0.0.1:8080".to_string()).trim_end_matches('/').to_string(),
    };
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or("");
    if !choose && (host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || "-._:[]/~".contains(c))) {
        return Err(problem(
            format!("url `{url}` is not an address the app can use"),
            "write where the server is, like https://app.example.com or http://127.0.0.1:8080",
        ));
    }
    let pages: Vec<&str> = list.iter().filter(|s| opens_bare(s)).map(|s| s.spec.id.as_str()).collect();
    let find = |id: &str| -> Result<usize, String> {
        match list.iter().position(|s| s.spec.id == id) {
            Some(i) if opens_bare(&list[i]) => Ok(i),
            Some(i) if list[i].spec.kind != Kind::Page => {
                Err(problem(format!("tab `{id}` is not a page"), format!("a tab shows a page; the pages that can be tabs are {}", pages.join(", "))))
            }
            Some(_) => Err(problem(
                format!("tab `{id}` needs input, and a tab is opened with none"),
                format!("pick a page whose route has no parameter and whose input is all optional: {}", pages.join(", ")),
            )),
            None => Err(problem(format!("tab `{id}` is not a script of this app"), format!("the pages that can be tabs are {}", pages.join(", ")))),
        }
    };
    let mut tabs: Vec<Tab> = Vec::new();
    match t.get("tabs") {
        None => {}
        Some(Value::Array(items)) => {
            for item in items {
                let (page, title, icon, android_icon) = match item {
                    Value::String(s) => (s.clone(), None, None, None),
                    Value::Table(tt) => {
                        if let Some(k) = tt.keys().find(|k| !["page", "title", "icon", "android_icon"].contains(&k.as_str())) {
                            return Err(problem(
                                format!("a tab has an unknown key `{k}`"),
                                "a tab is \"shard/page\" or { page = \"shard/page\", title = \"...\", icon = \"...\", android_icon = \"...\" }",
                            ));
                        }
                        let get = |k: &str| tt.get(k).and_then(|v| v.as_str()).map(str::to_string);
                        match get("page") {
                            Some(p) => (p, get("title"), get("icon"), get("android_icon")),
                            None => {
                                return Err(problem(
                                    "a tab has no `page`",
                                    "a tab is \"shard/page\" or { page = \"shard/page\", title = \"...\", icon = \"...\" }",
                                ));
                            }
                        }
                    }
                    _ => {
                        return Err(problem(
                            "`tabs` holds something that is not a tab",
                            "a tab is \"shard/page\" or { page = \"shard/page\", title = \"...\", icon = \"...\" }",
                        ));
                    }
                };
                let script = find(&page)?;
                if tabs.iter().any(|x| x.script == script) {
                    return Err(problem(format!("tab `{page}` is listed twice"), "list each page once"));
                }
                // The page's own title when it is fixed text, otherwise its name.
                let own = &list[script].spec.title;
                let title = title.unwrap_or_else(|| if own.contains("{{") || own.contains("{%") { title_of(&list[script].spec.name) } else { own.clone() });
                if !plain(&title) {
                    return Err(problem(
                        format!("the title `{title}` of tab `{page}` cannot be used"),
                        "give the tab a title of letters, digits and spaces: { page = \"...\", title = \"...\" }",
                    ));
                }
                let icon = icon.unwrap_or_else(|| "circle.grid.2x2".to_string());
                if icon.is_empty() || !icon.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.') {
                    return Err(problem(
                        format!("the icon `{icon}` of tab `{page}` is not an SF Symbol name"),
                        "use a name from Apple's SF Symbols, like doc.text or person.2",
                    ));
                }
                tabs.push(Tab { script, title, icon, android_icon });
            }
        }
        Some(_) => return Err(problem("`tabs` must be a list", "tabs = [\"shard/page\", \"shard/other_page\"]")),
    }
    if tabs.len() == 1 || tabs.len() > 5 {
        return Err(problem(
            format!("lists {} tab{}", tabs.len(), if tabs.len() == 1 { "" } else { "s" }),
            "a tab bar holds two to five tabs; leave `tabs` out for an app that is one stack of pages",
        ));
    }
    let start = match tabs.first() {
        Some(t) => t.script,
        None => match list.iter().position(|s| s.spec.method == "GET" && s.spec.path.is_empty() && opens_bare(s)) {
            Some(i) => i,
            None => {
                return Err(problem(
                    "names no tabs, and the app has no page at `GET /` to start from",
                    format!("add tabs = [...] with two to five of these pages: {}", pages.join(", ")),
                ));
            }
        },
    };
    let scheme = match text_of("scheme")? {
        Some(s) => {
            let lower = s.to_ascii_lowercase();
            let reserved = ["http", "https", "file", "about", "data", "blob", "javascript", "mailto", "tel"].contains(&lower.as_str());
            let ok = !reserved
                && !s.is_empty()
                && s.len() <= 32
                && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'));
            if !ok {
                return Err(problem(
                    format!("scheme `{s}` cannot be used as a custom URL scheme"),
                    "use lowercase letters and digits starting with a letter, like scheme = \"myapp\"",
                ));
            }
            Some(s)
        }
        None => None,
    };
    let mut domains = Vec::new();
    match t.get("domains") {
        None => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Some(d) = item.as_str() else {
                    return Err(problem("`domains` must be a list of hostnames", "domains = [\"app.example.com\"]"));
                };
                if d.is_empty() || !d.contains('.') || !d.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')) {
                    return Err(problem(format!("domain `{d}` is not a valid hostname"), "write a bare hostname like \"app.example.com\""));
                }
                domains.push(d.to_string());
            }
        }
        Some(_) => return Err(problem("`domains` must be a list of hostnames", "domains = [\"app.example.com\"]")),
    }
    let accent = match text_of("accent")? {
        Some(c) => {
            let hex = c.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Err(problem(format!("accent `{c}` is not a hex color"), "write a 6-digit hex color like accent = \"#2F6FED\""));
            }
            Some(c)
        }
        None => None,
    };
    let appearance = match text_of("appearance")?.as_deref() {
        None | Some("system") => "system".to_string(),
        Some("light") => "light".to_string(),
        Some("dark") => "dark".to_string(),
        Some(other) => return Err(problem(format!("unknown appearance `{other}`"), "appearance is \"system\", \"light\" or \"dark\"")),
    };
    let push = bool_of("push", false)?;
    let biometrics = bool_of("biometrics", false)?;
    let offline = bool_of("offline", true)?;
    let icon = match text_of("icon")? {
        Some(rel) => {
            let path = app.root.join(&rel);
            if !path.is_file() {
                return Err(problem(
                    format!("icon `{rel}` does not exist"),
                    format!("create a square PNG (e.g. 1024x1024) at {rel}, or remove `icon` from [mobile]"),
                ));
            }
            crate::icon::load_square_icon(&path).map_err(|e| problem(e, "use an 8-bit non-interlaced square PNG at least 64x64"))?;
            Some(path)
        }
        None => None,
    };
    let splash_bg = match text_of("splash_bg")? {
        Some(c) => {
            let hex = c.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Err(problem(format!("splash_bg `{c}` is not a hex color"), "write a 6-digit hex color like splash_bg = \"#111318\""));
            }
            Some(c)
        }
        None => None,
    };

    Ok(Config {
        display,
        target: camel(&app.name),
        id,
        url,
        choose,
        tabs,
        start,
        login: app.login.clone(),
        scheme,
        domains,
        accent,
        appearance,
        push,
        biometrics,
        offline,
        icon,
        splash_bg,
    })
}

/// The pages, in the order the server tries their routes: literal segments win over parameters.
pub fn pages<'a, 'b>(list: &'b [Script<'a>]) -> Vec<&'b Script<'a>> {
    let mut v: Vec<&Script> = list.iter().filter(|s| s.is_page() && s.spec.file_out.is_none()).collect();
    v.sort_by_key(|s| (s.spec.path.iter().map(|g| if matches!(g, Seg::Lit(_)) { 0u8 } else { 1 }).collect::<Vec<_>>(), s.spec.id.clone()));
    v
}

/// What a run wrote: (path under the project, whether it was written or kept as the author's).
pub struct Files {
    dir: PathBuf,
    pub written: Vec<String>,
    pub kept: Vec<String>,
}

impl Files {
    fn new(dir: &Path) -> Files {
        Files { dir: dir.to_path_buf(), written: Vec::new(), kept: Vec::new() }
    }
    /// A generated file: always what this run made.
    pub fn always(&mut self, rel: &str, content: &str) -> Result<(), String> {
        client::write(&self.dir.join(rel), content)?;
        self.written.push(rel.to_string());
        Ok(())
    }
    /// A file that belongs to the author once it exists.
    pub fn once(&mut self, rel: &str, content: &str) -> Result<(), String> {
        if self.dir.join(rel).exists() {
            self.kept.push(rel.to_string());
            return Ok(());
        }
        self.always(rel, content)
    }
}

pub fn command(root: &Path, rest: &[String], out: Option<&Path>, json: bool) -> i32 {
    let platform = match rest.first().map(String::as_str) {
        Some(p @ ("ios" | "android")) => p,
        Some(other) => {
            eprintln!("kumi: unknown platform `{other}`\n  fix: kumi mobile ios or kumi mobile android");
            return 2;
        }
        None => {
            eprintln!("usage: kumi mobile ios|android [--out <dir>]");
            return 2;
        }
    };
    let (app, _) = match crate::load(root, json).and_then(|l| l.whole_app(json)) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let made = client::scripts(&app).and_then(|list| {
        let cfg = config(&app, &list)?;
        let dir = out.map(Path::to_path_buf).unwrap_or_else(|| root.join("mobile").join(platform));
        let mut files = Files::new(&dir);
        let next = match platform {
            "ios" => ios::write(&app, &list, &cfg, &mut files)?,
            _ => android::write(&app, &list, &cfg, &mut files)?,
        };
        if let Some(ref icon_path) = cfg.icon {
            let img = crate::icon::load_square_icon(icon_path)?;
            match platform {
                "ios" => crate::icon::write_ios_app_icon(&dir, &img)?,
                _ => crate::icon::write_android_app_icons(&dir, &img)?,
            }
        }
        Ok((cfg, dir, files, next, list.iter().filter(|s| s.is_page() && s.spec.file_out.is_none()).count()))
    });
    match made {
        Ok((cfg, dir, files, next, pages)) => {
            let tabs = match cfg.tabs.len() {
                0 => "one stack".to_string(),
                n => format!("{n} tabs"),
            };
            let server = match (cfg.choose, cfg.url.is_empty()) {
                (false, _) => cfg.url.clone(),
                (true, true) => "the user picks".to_string(),
                (true, false) => format!("the user picks, {} filled in", cfg.url),
            };
            println!("kumi mobile: wrote {} · {} ({}) · {tabs}, {pages} pages · server {server}", client::shown(root, &dir), cfg.display, cfg.id);
            if !files.kept.is_empty() {
                println!("  kept as they are (yours): {}", files.kept.join(", "));
            }
            for line in next {
                println!("  {line}");
            }
            0
        }
        Err(e) => {
            eprintln!("kumi: {e}");
            1
        }
    }
}
