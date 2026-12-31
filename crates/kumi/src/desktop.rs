//! `kumi desktop macos|linux|windows|build|dev`: a native desktop app project around the
//! app's server-rendered pages.
//!
//! By default (`mode = "local"`), the desktop shell embeds the compiled Kumi server binary,
//! launches it on `127.0.0.1:0` with a local SQLite database in the OS application-data folder
//! and a per-launch `KUMI_DESKTOP_TOKEN`, and renders it in the OS webview (WKWebView on macOS,
//! WebKitGTK on Linux, WebView2 on Windows) with native menus, keyboard shortcuts, optional
//! tray icon, custom URL scheme, and `window.kumiNative` JS bridge.
//!
//! Files under `Generated/` (macOS) or `src/generated/` (Linux/Windows) are overwritten on
//! every run. Everything else is written once and belongs to the app's author.
use crate::client::{self, Script};
use crate::mobile::pages;
use crate::spec::{App, Kind, Seg, camel};
use std::path::{Path, PathBuf};
use std::process::Command;
use toml::Value;

pub mod macos;
mod rust;
/// The rule for a server address in `mode = "choose"`: the very file the Linux and Windows
/// shells carry, so that kumi.toml is held to what the app will accept.
#[path = "../templates/desktop/rust/server_origin.rs"]
pub mod server_origin;

/// The page that asks for a server, the same on every platform.
pub const PICKER_HTML: &str = include_str!("../templates/picker.html");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DesktopMode {
    Local,
    Remote,
    /// The person using the app picks the server on first launch.
    Choose,
}

impl DesktopMode {
    pub fn as_str(self) -> &'static str {
        match self {
            DesktopMode::Local => "local",
            DesktopMode::Remote => "remote",
            DesktopMode::Choose => "choose",
        }
    }
}

pub struct Shortcut {
    pub label: String,
    pub modifiers: Vec<String>,
    pub key: String,
    /// Target path when navigating to a page (`page = "shard/page"`).
    pub path: Option<String>,
    /// Custom JS event name when dispatching an event (`event = "kumi:palette"`).
    pub event: Option<String>,
}

#[derive(Default, Clone)]
pub struct Permissions {
    pub microphone: Option<String>,
    pub camera: Option<String>,
    pub screen_capture: Option<String>,
}

pub struct Config {
    pub display: String,
    pub target: String,
    pub crate_name: String,
    pub id: String,
    pub version: String,
    pub mode: DesktopMode,
    pub url: String,
    pub start_path: String,
    pub width: i64,
    pub height: i64,
    pub min_width: i64,
    pub min_height: i64,
    pub titlebar: String,
    pub tray: bool,
    pub hide_on_close: bool,
    pub permissions: Permissions,
    pub domains: Vec<String>,
    pub scheme: Option<String>,
    pub accent: Option<String>,
    pub appearance: String,
    pub shortcuts: Vec<Shortcut>,
    pub icon: Option<PathBuf>,
    pub update_url: Option<String>,
    pub login: Option<String>,
}

fn problem(msg: impl std::fmt::Display, fix: impl std::fmt::Display) -> String {
    format!("kumi.toml: [desktop] {msg}\n  fix: {fix}")
}

/// `url` under `mode = "choose"` is only what the picker starts out with.
pub fn choose_url_problem(table: &str, url: &str) -> String {
    format!(
        "kumi.toml: {table} url `{url}` cannot be a server address with mode = \"choose\"\n  fix: write https:// and a host, like url = \"https://app.example.com\", or leave `url` out: it only fills the address in for the user"
    )
}

fn plain(s: &str) -> bool {
    !s.is_empty() && s.len() <= 60 && s.chars().all(|c| c.is_alphanumeric() || " -.'+!".contains(c)) && s.trim() == s
}

fn title_of(name: &str) -> String {
    kumi_rt::http::humanize(name)
}

fn opens_bare(s: &Script) -> bool {
    s.spec.kind == Kind::Page
        && s.spec.file_out.is_none()
        && !s.spec.path.iter().any(|g| matches!(g, Seg::Param(_)))
        && s.spec.input.iter().all(|f| !f.required())
}

fn valid_hex_color(s: &str) -> bool {
    let hex = s.strip_prefix('#').unwrap_or("");
    hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn valid_scheme(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if ["http", "https", "file", "about", "data", "blob", "javascript", "mailto", "tel"].contains(&lower.as_str()) {
        return false;
    }
    !s.is_empty()
        && s.len() <= 32
        && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))
}

fn parse_shortcut_key(raw: &str) -> Result<(Vec<String>, String), String> {
    let parts: Vec<String> = raw.split('+').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return Err(problem(format!("shortcut key `{raw}` needs at least one modifier and a key"), "write e.g. key = \"cmd+n\" or key = \"cmd+shift+k\""));
    }
    let key = parts.last().unwrap().clone();
    if key.len() != 1 || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ',' | '.' | '/' | '[' | ']')) {
        return Err(problem(
            format!("shortcut key `{raw}` ends with unsupported key `{key}`"),
            "use a single letter, digit or punctuation key like \"cmd+n\" or \"cmd+k\"",
        ));
    }
    let mods = &parts[..parts.len() - 1];
    for m in mods {
        if !["cmd", "ctrl", "alt", "opt", "shift", "meta", "super"].contains(&m.as_str()) {
            return Err(problem(format!("shortcut key `{raw}` has unknown modifier `{m}`"), "valid modifiers are cmd, ctrl, alt, shift"));
        }
    }
    Ok((mods.to_vec(), key))
}

pub fn config(app: &App, list: &[Script]) -> Result<Config, String> {
    let text = std::fs::read_to_string(app.root.join("kumi.toml")).map_err(|e| format!("kumi.toml: {e}"))?;
    let all: toml::Table = text.parse().map_err(|e| format!("kumi.toml: {e}"))?;
    let empty = toml::Table::new();
    let t = match all.get("desktop") {
        None => &empty,
        Some(Value::Table(t)) => t,
        Some(_) => return Err(problem("must be a table", "write [desktop] on a line of its own, with name, id, mode and window settings under it")),
    };
    const KEYS: [&str; 13] = ["name", "id", "mode", "url", "start", "width", "height", "min_width", "min_height", "titlebar", "tray", "scheme", "shortcuts"];
    const EXTRA_KEYS: [&str; 8] = ["accent", "appearance", "icon", "update_url", "version", "hide_on_close", "permissions", "domains"];
    if let Some(k) = t.keys().find(|k| !KEYS.contains(&k.as_str()) && !EXTRA_KEYS.contains(&k.as_str())) {
        return Err(problem(format!("has an unknown key `{k}`"), format!("the keys are {}, {}", KEYS.join(", "), EXTRA_KEYS.join(", "))));
    }
    let text_of = |k: &str| match t.get(k) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(problem(format!("`{k}` must be a string"), format!("{k} = \"...\""))),
    };
    let int_of = |k: &str, default: i64, min: i64, max: i64| match t.get(k) {
        None => Ok(default),
        Some(Value::Integer(n)) if (*n >= min && *n <= max) => Ok(*n),
        Some(Value::Integer(n)) => Err(problem(format!("`{k}` ({n}) must be between {min} and {max}"), format!("{k} = {default}"))),
        Some(_) => Err(problem(format!("`{k}` must be an integer"), format!("{k} = {default}"))),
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
    let part_ok = |p: &str| {
        p.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && p.chars().last().is_some_and(|c| c.is_ascii_alphanumeric())
            && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    if id.split('.').count() < 2 || !id.split('.').all(part_ok) {
        return Err(problem(
            format!("id `{id}` cannot be used across platforms"),
            "write it like com.your-company.appname: two or more parts joined by dots, each starting with a letter, ending with a letter or digit, and containing only letters, digits and hyphens",
        ));
    }
    let version = text_of("version")?.unwrap_or_else(|| "1.0.0".to_string());
    let ver_ok = !version.is_empty()
        && version.len() <= 32
        && version.split('.').count() >= 2
        && version.split('.').count() <= 4
        && version.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !ver_ok {
        return Err(problem(format!("version `{version}` must be a numeric semver string"), "write e.g. version = \"1.0.0\""));
    }
    let mode = match text_of("mode")?.as_deref() {
        None | Some("local") => DesktopMode::Local,
        Some("remote") => DesktopMode::Remote,
        Some("choose") => DesktopMode::Choose,
        Some(other) => {
            return Err(problem(
                format!("unknown mode `{other}`"),
                "mode is \"local\" (embedded server, default), \"remote\" (one server, `url`) or \"choose\" (the user picks the server)",
            ));
        }
    };
    let url = match text_of("url")? {
        Some(u) if mode == DesktopMode::Choose => match server_origin::clean_origin(&u) {
            Some(origin) => origin,
            None => return Err(choose_url_problem("[desktop]", &u)),
        },
        None if mode == DesktopMode::Choose => String::new(),
        Some(u) => u.trim_end_matches('/').to_string(),
        None if mode == DesktopMode::Remote => {
            return Err(problem("`url` is required when mode = \"remote\"", "add url = \"https://app.example.com\" under [desktop]"));
        }
        None => "http://127.0.0.1:8080".to_string(),
    };
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or("");
    if mode != DesktopMode::Choose && (host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || "-._:[]/~".contains(c))) {
        return Err(problem(
            format!("url `{url}` is not an address the app can use"),
            "write where the server is, like https://app.example.com or http://127.0.0.1:8080",
        ));
    }

    let width = int_of("width", 1200, 320, 7680)?;
    let height = int_of("height", 800, 240, 4320)?;
    let min_width = int_of("min_width", 640.min(width), 240, width)?;
    let min_height = int_of("min_height", 480.min(height), 200, height)?;

    let titlebar = match text_of("titlebar")?.as_deref() {
        None | Some("default") => "default".to_string(),
        Some("inset") => "inset".to_string(),
        Some("hidden") => "hidden".to_string(),
        Some(other) => return Err(problem(format!("unknown titlebar `{other}`"), "titlebar is \"default\", \"inset\" or \"hidden\"")),
    };
    let tray = bool_of("tray", false)?;
    let hide_on_close = bool_of("hide_on_close", false)?;
    let mut permissions = Permissions::default();
    match t.get("permissions") {
        None => {}
        Some(Value::Table(pt)) => {
            const PERM_KEYS: [&str; 3] = ["microphone", "camera", "screen_capture"];
            if let Some(k) = pt.keys().find(|k| !PERM_KEYS.contains(&k.as_str())) {
                return Err(problem(format!("[desktop.permissions] has an unknown key `{k}`"), format!("the keys are {}", PERM_KEYS.join(", "))));
            }
            let perm_of = |k: &str, default_desc: String| -> Result<Option<String>, String> {
                match pt.get(k) {
                    None | Some(Value::Boolean(false)) => Ok(None),
                    Some(Value::Boolean(true)) => Ok(Some(default_desc)),
                    Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 240 && !s.chars().any(char::is_control) => Ok(Some(s.trim().to_string())),
                    Some(_) => {
                        Err(problem(format!("[desktop.permissions] `{k}` must be true, false, or a non-empty usage description"), format!("{k} = true")))
                    }
                }
            };
            permissions.microphone = perm_of("microphone", format!("{display} uses the microphone for audio and voice calls."))?;
            permissions.camera = perm_of("camera", format!("{display} uses the camera for video calls."))?;
            permissions.screen_capture = perm_of("screen_capture", format!("{display} captures your screen when you share it in a call."))?;
        }
        Some(_) => {
            return Err(problem("`permissions` must be a table", "write [desktop.permissions] with microphone = true, camera = true, screen_capture = true"));
        }
    }
    let mut domains = Vec::new();
    match t.get("domains") {
        None => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Some(raw) = item.as_str() else {
                    return Err(problem("`domains` entries must be strings", "write domains = [\"accounts.example.com\"]"));
                };
                let d = raw.trim().to_ascii_lowercase();
                let check = d.strip_prefix("*.").unwrap_or(&d);
                let ok = !check.is_empty()
                    && check.contains('.')
                    && !check.starts_with(['.', '-'])
                    && !check.ends_with(['.', '-'])
                    && !check.contains("..")
                    && check.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
                if !ok {
                    return Err(problem(
                        format!("domain `{raw}` is not a valid host pattern"),
                        "write bare hostnames or wildcard subdomains like domains = [\"accounts.example.com\", \"*.auth.example.com\"]",
                    ));
                }
                domains.push(d);
            }
        }
        Some(_) => return Err(problem("`domains` must be a list of hostnames", "write domains = [\"accounts.example.com\"]")),
    }
    let scheme = match text_of("scheme")? {
        Some(s) if valid_scheme(&s) => Some(s),
        Some(s) => {
            return Err(problem(
                format!("scheme `{s}` cannot be used as a custom URL scheme"),
                "use lowercase letters and digits starting with a letter, like scheme = \"myapp\" (not http/https/file)",
            ));
        }
        None => None,
    };
    let accent = match text_of("accent")? {
        Some(c) if valid_hex_color(&c) => Some(c),
        Some(c) => return Err(problem(format!("accent `{c}` is not a hex color"), "write a 6-digit hex color like accent = \"#2F6FED\"")),
        None => None,
    };
    let appearance = match text_of("appearance")?.as_deref() {
        None | Some("system") => "system".to_string(),
        Some("light") => "light".to_string(),
        Some("dark") => "dark".to_string(),
        Some(other) => return Err(problem(format!("unknown appearance `{other}`"), "appearance is \"system\", \"light\" or \"dark\"")),
    };

    let bare_pages: Vec<&str> = list.iter().filter(|s| opens_bare(s)).map(|s| s.spec.id.as_str()).collect();
    let find_bare = |id: &str, what: &str| -> Result<usize, String> {
        match list.iter().position(|s| s.spec.id == id) {
            Some(i) if opens_bare(&list[i]) => Ok(i),
            Some(i) if list[i].spec.kind != Kind::Page => {
                Err(problem(format!("{what} `{id}` is not a page"), format!("the pages that can be opened directly are {}", bare_pages.join(", "))))
            }
            Some(_) => Err(problem(
                format!("{what} `{id}` needs input"),
                format!("pick a page whose route has no parameter and whose input is all optional: {}", bare_pages.join(", ")),
            )),
            None => Err(problem(format!("{what} `{id}` is not a script of this app"), format!("the pages are {}", bare_pages.join(", ")))),
        }
    };

    let valid_remote_path =
        |p: &str| p.starts_with('/') && !p.starts_with("//") && !p.starts_with("/\\") && !p.chars().any(|c| c.is_control() || c.is_whitespace());
    let start_path = match text_of("start")? {
        Some(s) if s.starts_with('/') => {
            if !valid_remote_path(&s) {
                return Err(problem(format!("start path `{s}` is not a valid relative path"), "write a path like start = \"/\" or start = \"/inbox\""));
            }
            if mode == DesktopMode::Local {
                let path_no_query = s.split('?').next().unwrap_or(&s);
                let matched = list.iter().any(|p| opens_bare(p) && client::route(p.spec) == path_no_query);
                if !matched {
                    let routes: Vec<String> = list.iter().filter(|p| opens_bare(p)).map(|p| client::route(p.spec)).collect();
                    return Err(problem(
                        format!("start path `{s}` does not match any page that opens without input"),
                        format!("pick one of {} or a script id like {}", routes.join(", "), bare_pages.join(", ")),
                    ));
                }
            }
            s
        }
        Some(s) => client::route(list[find_bare(&s, "start")?].spec),
        None => match list.iter().position(|s| s.spec.method == "GET" && s.spec.path.is_empty() && opens_bare(s)) {
            Some(i) => client::route(list[i].spec),
            None => match list.iter().position(opens_bare) {
                Some(i) => client::route(list[i].spec),
                None if mode != DesktopMode::Local => "/".to_string(),
                None => {
                    return Err(problem("has no page that opens without input", "add a page at `GET /` or set start = \"shard/page\" under [desktop]"));
                }
            },
        },
    };

    let mut shortcuts = Vec::new();
    match t.get("shortcuts") {
        None => {}
        Some(Value::Array(items)) => {
            for item in items {
                let Value::Table(st) = item else {
                    return Err(problem("`shortcuts` entries must be tables", "write shortcuts = [{ key = \"cmd+n\", page = \"shard/page\" }]"));
                };
                if let Some(k) = st.keys().find(|k| !["key", "page", "path", "event", "label"].contains(&k.as_str())) {
                    return Err(problem(format!("shortcut has unknown key `{k}`"), "shortcut keys are key, label, and one of page, path or event"));
                }
                let get_str = |k: &str| st.get(k).and_then(Value::as_str).map(str::to_string);
                let Some(raw_key) = get_str("key") else {
                    return Err(problem("a shortcut is missing `key`", "add key = \"cmd+n\""));
                };
                let (modifiers, key) = parse_shortcut_key(&raw_key)?;
                let page_id = get_str("page");
                let raw_path = get_str("path");
                let event = get_str("event");
                let chosen = usize::from(page_id.is_some()) + usize::from(raw_path.is_some()) + usize::from(event.is_some());
                if chosen != 1 {
                    return Err(problem(
                        format!("shortcut `{raw_key}` must set either `page`, `path`, or `event` (not multiple)"),
                        "use page = \"shard/page\" (or path = \"/...\" in remote mode) to navigate, or event = \"kumi:palette\" to fire a DOM event",
                    ));
                }
                let (path, default_label) = match (page_id, raw_path) {
                    (Some(pid), None) => {
                        let idx = find_bare(&pid, "shortcut page")?;
                        let route = client::route(list[idx].spec);
                        let lbl = title_of(&list[idx].spec.name);
                        (Some(route), lbl)
                    }
                    (None, Some(rp)) => {
                        if !valid_remote_path(&rp) {
                            return Err(problem(format!("shortcut path `{rp}` is not a valid relative path"), "write a path like path = \"/settings\""));
                        }
                        let lbl = title_of(rp.trim_start_matches('/').split(['/', '?']).next().filter(|s| !s.is_empty()).unwrap_or("home"));
                        (Some(rp), lbl)
                    }
                    _ => {
                        let ev = event.clone().unwrap_or_default();
                        (None, title_of(&ev.replace([':', '-', '.'], "_")))
                    }
                };
                let label = get_str("label").unwrap_or(default_label);
                if !plain(&label) {
                    return Err(problem(format!("shortcut label `{label}` cannot be used"), "use letters, digits and spaces"));
                }
                shortcuts.push(Shortcut { label, modifiers, key, path, event });
            }
        }
        Some(_) => {
            return Err(problem("`shortcuts` must be a list", "shortcuts = [{ key = \"cmd+n\", page = \"shard/page\" }]"));
        }
    }

    let icon = match text_of("icon")? {
        Some(rel) => {
            let path = app.root.join(&rel);
            if !path.is_file() {
                return Err(problem(
                    format!("icon `{rel}` does not exist"),
                    format!("create a square PNG (e.g. 1024x1024) at {rel}, or remove `icon` from [desktop]"),
                ));
            }
            crate::icon::load_square_icon(&path).map_err(|e| problem(e, "use an 8-bit non-interlaced square PNG at least 64x64"))?;
            Some(path)
        }
        None => None,
    };
    let update_url = match text_of("update_url")? {
        Some(u) if u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost") => Some(u),
        Some(u) => {
            return Err(problem(format!("update_url `{u}` must use https://"), "write update_url = \"https://releases.example.com/latest.json\""));
        }
        None => None,
    };

    let crate_name = format!("{}-desktop", app.name.replace('_', "-"));
    Ok(Config {
        display,
        target: camel(&app.name),
        crate_name,
        id,
        version,
        mode,
        url,
        start_path,
        width,
        height,
        min_width,
        min_height,
        titlebar,
        tray,
        hide_on_close,
        permissions,
        domains,
        scheme,
        accent,
        appearance,
        shortcuts,
        icon,
        update_url,
        login: app.login.clone(),
    })
}

pub struct Files {
    dir: PathBuf,
    pub written: Vec<String>,
    pub kept: Vec<String>,
}

impl Files {
    fn new(dir: &Path) -> Files {
        Files { dir: dir.to_path_buf(), written: Vec::new(), kept: Vec::new() }
    }
    pub fn always(&mut self, rel: &str, content: &str) -> Result<(), String> {
        client::write(&self.dir.join(rel), content)?;
        self.written.push(rel.to_string());
        Ok(())
    }
    pub fn once(&mut self, rel: &str, content: &str) -> Result<(), String> {
        if self.dir.join(rel).exists() {
            self.kept.push(rel.to_string());
            return Ok(());
        }
        self.always(rel, content)
    }
}

fn host_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

fn generate_platform(
    root: &Path,
    app: &App,
    list: &[Script],
    cfg: &Config,
    platform: &str,
    out: Option<&Path>,
) -> Result<(PathBuf, Files, Vec<String>), String> {
    let dir = out.map(Path::to_path_buf).unwrap_or_else(|| root.join("desktop").join(platform));
    let mut files = Files::new(&dir);
    let next = match platform {
        "macos" => macos::write(app, list, cfg, &mut files)?,
        "linux" => rust::write(list, cfg, "linux", &mut files)?,
        "windows" => rust::write(list, cfg, "windows", &mut files)?,
        other => return Err(format!("unknown desktop platform `{other}`")),
    };
    if let Some(ref icon_path) = cfg.icon {
        let img = crate::icon::load_square_icon(icon_path)?;
        match platform {
            "macos" => crate::icon::write_macos_desktop_icon(&dir, &img)?,
            "linux" => crate::icon::write_linux_desktop_icons(&dir, &img)?,
            "windows" => crate::icon::write_windows_desktop_icon(&dir, &img)?,
            _ => {}
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("build.sh");
        if script.exists()
            && let Ok(meta) = std::fs::metadata(&script)
        {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&script, perms);
        }
    }
    Ok((dir, files, next))
}

pub fn command(root: &Path, rest: &[String], out: Option<&Path>, release: bool, json: bool) -> i32 {
    let sub = match rest.first().map(String::as_str) {
        Some(s) => s,
        None => {
            eprintln!(
                "usage: kumi desktop macos|linux|windows [--out <dir>]\n       kumi desktop build [macos|linux|windows] [--release] [--out <dir>]\n       kumi desktop dev [--out <dir>]"
            );
            return 2;
        }
    };
    match sub {
        "macos" | "linux" | "windows" => {
            let (app, _) = match crate::load(root, json).and_then(|l| l.whole_app(json)) {
                Ok(x) => x,
                Err(code) => return code,
            };
            let made = client::scripts(&app).and_then(|list| {
                let cfg = config(&app, &list)?;
                let (dir, files, next) = generate_platform(root, &app, &list, &cfg, sub, out)?;
                Ok((cfg, dir, files, next, pages(&list).len()))
            });
            match made {
                Ok((cfg, dir, files, next, page_count)) => {
                    println!(
                        "kumi desktop: wrote {} · {} ({}) · mode {}, {}x{}, {} pages",
                        client::shown(root, &dir),
                        cfg.display,
                        cfg.id,
                        cfg.mode.as_str(),
                        cfg.width,
                        cfg.height,
                        page_count
                    );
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
        "build" | "dev" => {
            let is_dev = sub == "dev";
            let platform = rest.get(1).map(String::as_str).unwrap_or(host_platform());
            if !["macos", "linux", "windows"].contains(&platform) {
                eprintln!("kumi: unknown desktop platform `{platform}`\n  fix: kumi desktop {sub} [macos|linux|windows]");
                return 2;
            }
            if platform != host_platform() {
                eprintln!(
                    "kumi: `kumi desktop {sub}` for `{platform}` must run on {platform} (this machine is {})\n  fix: run `kumi desktop {platform}` to generate the project, then build it on {platform}",
                    host_platform()
                );
                return 1;
            }
            let (app, _) = match crate::load(root, json).and_then(|l| l.whole_app(json)) {
                Ok(x) => x,
                Err(code) => return code,
            };
            let (cfg, dir) = match client::scripts(&app).and_then(|list| {
                let cfg = config(&app, &list)?;
                let (dir, _, _) = generate_platform(root, &app, &list, &cfg, platform, out)?;
                Ok((cfg, dir))
            }) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("kumi: {e}");
                    return 1;
                }
            };
            let use_release = release && !is_dev;
            let server_bin = if cfg.mode == DesktopMode::Local {
                let mut d = crate::diag::Diags::default();
                let opts = crate::driver::Opts { release: use_release, fresh: false, filter: None, skip: std::collections::BTreeSet::new(), only: None };
                match crate::driver::run(&app, crate::driver::Mode::Build, &opts, &mut d) {
                    Ok(out) => Some(out.binary.expect("build produces a binary")),
                    Err(e) => {
                        d.print(json);
                        eprintln!("kumi: {e}");
                        return 1;
                    }
                }
            } else {
                None
            };
            let status = match platform {
                "macos" | "linux" => {
                    let mut cmd = Command::new("bash");
                    cmd.arg(dir.join("build.sh")).current_dir(&dir);
                    if let Some(ref bin) = server_bin {
                        cmd.arg("--server").arg(bin);
                    }
                    if !use_release {
                        cmd.arg("--debug");
                    }
                    cmd.status()
                }
                "windows" => {
                    let mut cmd = Command::new("powershell");
                    cmd.args(["-ExecutionPolicy", "Bypass", "-File"]).arg(dir.join("build.ps1")).current_dir(&dir);
                    if let Some(ref bin) = server_bin {
                        cmd.arg("-Server").arg(bin);
                    }
                    if !use_release {
                        cmd.arg("-DebugBuild");
                    }
                    cmd.status()
                }
                _ => unreachable!(),
            };
            match status {
                Ok(s) if s.success() => {}
                Ok(s) => return s.code().unwrap_or(1),
                Err(e) => {
                    eprintln!("kumi: failed to build desktop app: {e}");
                    return 1;
                }
            }
            if is_dev {
                let launch = match platform {
                    "macos" => Command::new(dir.join(format!("build/{}.app/Contents/MacOS/{}", cfg.target, cfg.target))).status(),
                    "linux" => Command::new(dir.join(format!("build/{}.AppDir/usr/bin/{}", cfg.crate_name, cfg.crate_name))).status(),
                    "windows" => Command::new(dir.join(format!("build/{}/{}.exe", cfg.crate_name, cfg.crate_name))).status(),
                    _ => unreachable!(),
                };
                return match launch {
                    Ok(s) => s.code().unwrap_or(0),
                    Err(e) => {
                        eprintln!("kumi: failed to launch desktop app: {e}");
                        1
                    }
                };
            }
            0
        }
        other => {
            eprintln!("kumi: unknown desktop command `{other}`\n  fix: use macos, linux, windows, build or dev");
            2
        }
    }
}
