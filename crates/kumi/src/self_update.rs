//! Per-project CLI version pinning (`kumi = "..."` in `kumi.toml` or `.kumi-version`)
//! and `kumi self-update`: update or switch the installed `kumi` binary in one command.
use std::path::{Path, PathBuf};
use std::process::Command;

/// Default base URL for release archives (`<base>/download/v<ver>/kumi-<target>.tar.gz` and
/// `SHA256SUMS`, or `<base>/latest/download/...`). Override with `KUMI_RELEASE_URL` or
/// `--from <path|url>` (set `KUMI_RELEASE_URL=""` to disable remote release checks).
pub const DEFAULT_RELEASE_URL: &str = "https://github.com/iteration-lab-com/kumi/releases";

fn release_base(from: Option<String>) -> String {
    if let Some(f) = from {
        return f;
    }
    match std::env::var("KUMI_RELEASE_URL") {
        Ok(v) => v,
        Err(_) => DEFAULT_RELEASE_URL.to_string(),
    }
}

/// A semantic version `major.minor.patch` (ignoring an optional `-pre` / `+build` suffix for ordering).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<SemVer, String> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let core = s.split(['-', '+']).next().unwrap_or("");
        let mut parts = core.split('.');
        let major = parts.next().and_then(|p| p.parse::<u64>().ok()).ok_or_else(|| format!("invalid version `{raw}`"))?;
        let minor = parts.next().and_then(|p| p.parse::<u64>().ok()).ok_or_else(|| format!("invalid version `{raw}`"))?;
        let patch = parts.next().and_then(|p| p.parse::<u64>().ok()).ok_or_else(|| format!("invalid version `{raw}`"))?;
        if parts.next().is_some() {
            return Err(format!("invalid version `{raw}`"));
        }
        Ok(SemVer { major, minor, patch })
    }

    /// Parse a stable `MAJOR.MINOR.PATCH` version (optional leading `v`), refusing pre-release
    /// tags such as `0.2.0-rc.1` so `latest` checks only advertise stable releases.
    pub fn parse_stable(raw: &str) -> Result<SemVer, String> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        if s.contains('-') {
            return Err(format!("`{raw}` is a pre-release version"));
        }
        Self::parse(raw)
    }

    pub fn current() -> SemVer {
        SemVer::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is valid semver")
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// A version requirement written in `kumi.toml` (`kumi = "..."`) or `.kumi-version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionReq {
    /// Exact version: `"0.2.1"` or `"=0.2.1"`.
    Exact(SemVer),
    /// Caret compatible: `"^0.2.1"` (same major if > 0, else same minor, >= patch).
    Caret(SemVer),
    /// Minimum version: `">=0.2.1"`.
    AtLeast(SemVer),
    /// Patch wildcard: `"0.2.x"` or `"0.2.*"`.
    Wildcard { major: u64, minor: u64 },
}

impl VersionReq {
    pub fn parse(raw: &str) -> Result<VersionReq, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("version pin cannot be empty".into());
        }
        if let Some(rest) = s.strip_prefix(">=") {
            return Ok(VersionReq::AtLeast(SemVer::parse(rest)?));
        }
        if let Some(rest) = s.strip_prefix('^') {
            return Ok(VersionReq::Caret(SemVer::parse(rest)?));
        }
        if let Some(rest) = s.strip_prefix('=') {
            return Ok(VersionReq::Exact(SemVer::parse(rest)?));
        }
        let body = s.strip_prefix('v').unwrap_or(s);
        let parts: Vec<&str> = body.split('.').collect();
        if parts.len() == 3 && matches!(parts[2], "x" | "X" | "*") {
            let major = parts[0].parse::<u64>().map_err(|_| format!("invalid version pin `{raw}`"))?;
            let minor = parts[1].parse::<u64>().map_err(|_| format!("invalid version pin `{raw}`"))?;
            return Ok(VersionReq::Wildcard { major, minor });
        }
        Ok(VersionReq::Exact(SemVer::parse(body)?))
    }

    pub fn matches(&self, v: SemVer) -> bool {
        match *self {
            VersionReq::Exact(want) => v == want,
            VersionReq::AtLeast(min) => v >= min,
            VersionReq::Caret(base) => {
                if v < base {
                    return false;
                }
                if base.major > 0 { v.major == base.major } else { v.major == 0 && v.minor == base.minor }
            }
            VersionReq::Wildcard { major, minor } => v.major == major && v.minor == minor,
        }
    }

    /// A concrete version string to pass to `kumi self-update --to` in diagnostics.
    pub fn suggested_target(&self) -> String {
        match *self {
            VersionReq::Exact(v) | VersionReq::Caret(v) | VersionReq::AtLeast(v) => v.to_string(),
            VersionReq::Wildcard { major, minor } => format!("{major}.{minor}.0"),
        }
    }
}

/// Read the app's pinned `kumi` version, if any: `kumi = "..."` in `kumi.toml` takes
/// precedence, else `.kumi-version` in `root`. Returns `Ok(Some((source_file, raw_req)))`.
pub fn pinned_in_table(root: &Path, table: &toml::Table) -> Result<Option<(String, String)>, String> {
    if let Some(val) = table.get("kumi") {
        let Some(s) = val.as_str() else {
            return Err("`kumi` in kumi.toml must be a version string, e.g. kumi = \"0.1.0\" or \"^0.1.0\"".into());
        };
        return Ok(Some(("kumi.toml".to_string(), s.trim().to_string())));
    }
    let pin_file = root.join(".kumi-version");
    if pin_file.is_file() {
        let raw = std::fs::read_to_string(&pin_file).map_err(|e| format!(".kumi-version: cannot read: {e}"))?;
        let line = raw.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or("").to_string();
        if !line.is_empty() {
            return Ok(Some((".kumi-version".to_string(), line)));
        }
    }
    Ok(None)
}

/// Read the app's pinned version from disk, when inside an app.
pub fn pinned_in_root(root: &Path) -> Result<Option<(String, String)>, String> {
    let text = std::fs::read_to_string(root.join("kumi.toml")).map_err(|e| format!("kumi.toml: cannot read: {e}"))?;
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| format!("kumi.toml: not valid TOML: {e}"))?;
    pinned_in_table(root, &table)
}

pub struct UpdateArgs<'a> {
    pub root: Option<&'a Path>,
    pub check: bool,
    pub dry_run: bool,
    pub to: Option<&'a str>,
    pub from: Option<&'a Path>,
    pub out: Option<&'a Path>,
    pub json: bool,
}

fn platform_triple() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("linux-x86_64"),
        ("linux", "aarch64") => Ok("linux-aarch64"),
        ("macos", "aarch64") => Ok("macos-aarch64"),
        ("macos", "x86_64") => Ok("macos-x86_64"),
        (os, arch) => Err(format!("prebuilt binaries are not published for {os}-{arch}; pass `--from <kumi repo>` to build from source")),
    }
}

fn target_exe(out: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = out {
        return Ok(p.to_path_buf());
    }
    std::env::current_exe().map_err(|e| format!("cannot locate current kumi binary: {e}"))
}

/// Run `<bin> version` and extract its reported semver (e.g. `kumi 0.1.0 (format 1)` -> `0.1.0`).
fn probe_binary_version(bin: &Path) -> Result<(String, String), String> {
    let out = Command::new(bin).arg("version").output().map_err(|e| format!("cannot run candidate binary {}: {e}", bin.display()))?;
    if !out.status.success() {
        return Err(format!("candidate binary {} failed `version` (exit {:?})", bin.display(), out.status.code()));
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let ver = line
        .strip_prefix("kumi ")
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or_else(|| format!("candidate binary {} printed unexpected version output: `{line}`", bin.display()))?
        .to_string();
    // Ensure it parses as semver.
    let _ = SemVer::parse(&ver)?;
    Ok((ver, line))
}

/// Atomically replace `dest` with `src` after checking permissions and verifying `version` works.
fn install_binary(src: &Path, dest: &Path) -> Result<(String, String), String> {
    let parent = dest.parent().ok_or_else(|| format!("cannot find parent folder of {}", dest.display()))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let staged = parent.join(format!(".kumi.self-update.{}.new", std::process::id()));
    std::fs::copy(src, &staged).map_err(|e| format!("cannot stage new binary to {}: {e}", staged.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
    }
    let verified = match probe_binary_version(&staged) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(e);
        }
    };
    if let Err(e) = std::fs::rename(&staged, dest) {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("cannot replace {}: {e}", dest.display()));
    }
    Ok(verified)
}

/// How `curl` is asked for `url`: the web's two protocols only, an `https` address never
/// answered over plain `http` after a redirect, and nothing in the address taken for an option.
fn curl(url: &str, seconds: &str) -> Command {
    let only = if url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) { "=https" } else { "=https,http" };
    let mut c = Command::new("curl");
    c.args(["-fsSL", "--proto", only, "--proto-redir", only, "--connect-timeout", "10", "--max-time", seconds, "--url", url]);
    c
}

/// A new folder in the temp folder that nobody else can write to or look into. Made, never
/// taken over: in a temp folder that everyone shares, a name that can be guessed may be
/// there already, as another user's, who could then swap what was checked for something else.
fn private_folder() -> Result<PathBuf, String> {
    use std::hash::{BuildHasher, Hasher};
    let mut last = String::new();
    for _ in 0..8 {
        let any = std::collections::hash_map::RandomState::new().build_hasher().finish();
        let dir = std::env::temp_dir().join(format!("kumi-self-update-{any:016x}"));
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        match make.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last = format!("{}: {e}", dir.display()),
        }
    }
    Err(format!("cannot create a temp folder ({last})"))
}

/// The `kumi` program of a release archive, as bytes. Nothing is unpacked: `tar` is asked
/// for one entry and writes it to its output, so whatever else the archive names (a path
/// with `..`, an absolute one, a link) is never made on this machine.
fn program_in(archive: &Path) -> Result<Vec<u8>, String> {
    let tar = |how: &str, entry: Option<&str>| -> Result<Vec<u8>, String> {
        let out = Command::new("tar").arg(how).arg(archive).args(entry).output().map_err(|e| format!("cannot run tar: {e}"))?;
        if out.status.success() { Ok(out.stdout) } else { Err(format!("tar cannot read the archive: {}", String::from_utf8_lossy(&out.stderr).trim())) }
    };
    let list = tar("-tzf", None)?;
    let list = String::from_utf8_lossy(&list);
    // `kumi`, or `kumi` in the one folder a release is packed as.
    let is_program = |entry: &&str| {
        let path = entry.strip_prefix("./").unwrap_or(entry);
        path == "kumi"
            || path.strip_suffix("/kumi").is_some_and(|dir| {
                !dir.starts_with(['.', '-']) && !dir.is_empty() && dir.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            })
    };
    let mut found = list.lines().filter(is_program);
    let entry = found.next().ok_or("the archive holds no `kumi` program")?;
    if found.next().is_some() {
        return Err("the archive holds more than one `kumi` program".into());
    }
    let program = tar("-xzOf", Some(entry))?;
    if program.is_empty() {
        return Err(format!("`{entry}` in the archive is not a file with a program in it"));
    }
    Ok(program)
}

fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        return std::fs::read(path).map_err(|e| format!("cannot read {url}: {e}"));
    }
    let out = curl(url, "120").output().map_err(|e| format!("cannot run curl to fetch {url}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("download failed for {url}: {err}"));
    }
    Ok(out.stdout)
}

fn archive_exists(url: &str) -> Result<(), String> {
    if let Some(path) = url.strip_prefix("file://") {
        return if Path::new(path).is_file() { Ok(()) } else { Err(format!("file not found at {url}")) };
    }
    let out = curl(url, "15").args(["-I", "-o", "/dev/null"]).output().map_err(|e| format!("cannot run curl to check {url}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("HTTP error checking {url}") } else { err });
    }
    Ok(())
}

fn manifest_has_entry(sums_text: &str, filename: &str) -> bool {
    sums_text.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let Some(_hash) = parts.next() else { return false };
        let Some(name) = parts.next() else { return false };
        name.trim_start_matches('*') == filename
    })
}

fn verify_sha256(bytes: &[u8], sums_text: &str, filename: &str) -> Result<String, String> {
    let actual = kumi_rt::sha::hex(&kumi_rt::sha::sha256(bytes));
    let expected = sums_text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let hash = parts.next()?;
            let name = parts.next()?.trim_start_matches('*');
            (name == filename).then(|| hash.to_ascii_lowercase())
        })
        .next()
        .ok_or_else(|| format!("SHA256SUMS has no entry for `{filename}`"))?;
    if actual != expected {
        return Err(format!("SHA-256 mismatch for `{filename}`: expected {expected}, got {actual}"));
    }
    Ok(actual)
}

fn release_download_urls(base: &str, target_ver: Option<&str>, archive: &str) -> (String, String) {
    let base = base.trim_end_matches('/');
    match target_ver {
        Some(v) => {
            let tag = if v.starts_with('v') { v.to_string() } else { format!("v{v}") };
            (format!("{base}/download/{tag}/{archive}"), format!("{base}/download/{tag}/SHA256SUMS"))
        }
        None => (format!("{base}/latest/download/{archive}"), format!("{base}/latest/download/SHA256SUMS")),
    }
}

/// Extract the latest stable `SemVer` from a release metadata response:
/// - a plain-text `LATEST` file (`0.2.0` or `v0.2.0`)
/// - a redirected release URL (`.../releases/tag/v0.2.0`)
/// - a GitHub Releases JSON object (`{"tag_name":"v0.2.0","prerelease":false,"draft":false}`)
/// - a GitHub Releases JSON array (picks the highest non-draft, non-prerelease stable tag)
pub fn parse_latest_stable_tag(raw: &str) -> Result<SemVer, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty release version response".into());
    }
    if s.starts_with('{') || s.starts_with('[') {
        let val = kumi_rt::json::Json::parse(s).map_err(|e| format!("cannot parse release JSON: {e}"))?;
        let items: Vec<&kumi_rt::json::Json> = match &val {
            kumi_rt::json::Json::Arr(arr) => arr.iter().collect(),
            obj @ kumi_rt::json::Json::Obj(_) => vec![obj],
            _ => return Err("unexpected JSON release metadata".into()),
        };
        let mut best: Option<SemVer> = None;
        for item in items {
            if item.flag("draft").unwrap_or(false) || item.flag("prerelease").unwrap_or(false) {
                continue;
            }
            let Some(tag) = item.text("tag_name").or_else(|| item.text("version")) else {
                continue;
            };
            if let Ok(ver) = SemVer::parse_stable(tag) {
                best = Some(best.map_or(ver, |b| b.max(ver)));
            }
        }
        return best.ok_or_else(|| "no stable release found in release metadata".into());
    }
    if let Some((_, tail)) = s.rsplit_once("/tag/") {
        let tag = tail.split(['?', '#', '/']).next().unwrap_or("");
        return SemVer::parse_stable(tag);
    }
    let first = s.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or("");
    SemVer::parse_stable(first)
}

/// Resolve the latest stable release version from a release base URL (e.g. a GitHub `/releases`
/// URL or a static mirror hosting `LATEST` / `latest.json`). Never selects `-rc` pre-releases.
pub fn resolve_latest_stable(base: &str) -> Result<SemVer, String> {
    let base = base.trim_end_matches('/');
    // 1. Static mirror `LATEST` file or GitHub Releases `latest/download/LATEST` asset.
    for url in [format!("{base}/LATEST"), format!("{base}/latest/download/LATEST")] {
        if let Ok(bytes) = fetch_bytes(&url)
            && let Ok(ver) = parse_latest_stable_tag(&String::from_utf8_lossy(&bytes))
        {
            return Ok(ver);
        }
    }
    // 2. GitHub Releases redirect (`<base>/latest` -> `.../releases/tag/vX.Y.Z`).
    let latest_url = format!("{base}/latest");
    if !base.starts_with("file://")
        && let Ok(out) = curl(&latest_url, "30").args(["-o", "/dev/null", "-w", "%{url_effective}"]).output()
        && out.status.success()
    {
        let eff = String::from_utf8_lossy(&out.stdout);
        if let Ok(ver) = parse_latest_stable_tag(&eff) {
            return Ok(ver);
        }
    }
    // 3. JSON metadata at `<base>/latest` (e.g. GitHub API `.../releases/latest`) or `<base>/latest.json`.
    for url in [latest_url, format!("{base}/latest.json")] {
        if let Ok(bytes) = fetch_bytes(&url)
            && let Ok(ver) = parse_latest_stable_tag(&String::from_utf8_lossy(&bytes))
        {
            return Ok(ver);
        }
    }
    Err(format!("could not read a stable release version from {base}"))
}

/// `kumi version [--check] [--json]`: inspect the installed version, the current project's pin
/// (when inside an app), and (with `--check`) the latest stable release from `KUMI_RELEASE_URL`
/// or `--from <url>`. Exits 1 on a project pin mismatch or when a newer stable release exists.
pub fn check_version(root: Option<&Path>, check_remote: bool, from: Option<&Path>, json: bool) -> i32 {
    let current = SemVer::current();
    let format = crate::upgrade::FORMAT;

    let mut pin_file: Option<String> = None;
    let mut pin_raw: Option<String> = None;
    let mut pin_ok: Option<bool> = None;
    let mut pin_err: Option<String> = None;
    let mut pin_target: Option<String> = None;

    if let Some(r) = root {
        match pinned_in_root(r) {
            Ok(Some((file, raw))) => match VersionReq::parse(&raw) {
                Ok(req) => {
                    pin_ok = Some(req.matches(current));
                    pin_target = Some(req.suggested_target());
                    pin_file = Some(file);
                    pin_raw = Some(raw);
                }
                Err(e) => {
                    pin_ok = Some(false);
                    pin_err = Some(format!("{file}: {e}"));
                    pin_file = Some(file);
                    pin_raw = Some(raw);
                }
            },
            Ok(None) => {}
            Err(e) => {
                pin_err = Some(e);
            }
        }
    }

    let mut latest: Option<SemVer> = None;
    let mut remote_note: Option<String> = None;
    let mut remote_err: Option<String> = None;
    let mut update_available = false;

    if check_remote {
        let from_url =
            from.map(|p| p.to_string_lossy().into_owned()).filter(|s| s.starts_with("http://") || s.starts_with("https://") || s.starts_with("file://"));
        let base = release_base(from_url);
        if base.trim().is_empty() {
            remote_note = Some("no release URL configured (set KUMI_RELEASE_URL or pass --from <url>)".into());
        } else {
            match resolve_latest_stable(&base) {
                Ok(ver) => {
                    update_available = ver > current;
                    latest = Some(ver);
                }
                Err(e) => {
                    remote_err = Some(e);
                }
            }
        }
    }

    if json {
        let mut out = format!("{{\"version\":\"{current}\",\"format\":{format}");
        out.push_str(",\"pin\":");
        match (&pin_file, &pin_raw) {
            (Some(f), Some(r)) => {
                out.push_str("{\"file\":");
                kumi_rt::json::str_into(&mut out, f);
                out.push_str(",\"requirement\":");
                kumi_rt::json::str_into(&mut out, r);
                out.push_str(&format!(",\"matches\":{}}}", pin_ok.unwrap_or(false)));
            }
            _ => out.push_str("null"),
        }
        out.push_str(",\"latest\":");
        match latest {
            Some(v) => kumi_rt::json::str_into(&mut out, &v.to_string()),
            None => out.push_str("null"),
        }
        out.push_str(&format!(",\"update_available\":{update_available}"));
        if let Some(err) = pin_err.as_deref().or(remote_err.as_deref()) {
            out.push_str(",\"error\":");
            kumi_rt::json::str_into(&mut out, err);
        } else if let Some(note) = &remote_note {
            out.push_str(",\"note\":");
            kumi_rt::json::str_into(&mut out, note);
        }
        out.push('}');
        println!("{out}");
    } else {
        println!("kumi {current} (format {format})");
        if let (Some(f), Some(r)) = (&pin_file, &pin_raw) {
            if let Some(err) = &pin_err {
                eprintln!("  pin: invalid ({err})");
            } else if pin_ok == Some(true) {
                println!("  pin: {r} in {f} (ok)");
            } else {
                let target = pin_target.as_deref().unwrap_or(r.as_str());
                eprintln!("  pin: {r} in {f} (mismatch — run `kumi self-update --to {target}`)");
            }
        }
        if check_remote {
            if let Some(v) = latest {
                if update_available {
                    println!("  latest: {v} (update available — run `kumi self-update`)");
                } else {
                    println!("  latest: {v} (up to date)");
                }
            } else if let Some(err) = &remote_err {
                eprintln!("  latest: unavailable ({err})");
            } else if let Some(note) = &remote_note {
                println!("  latest: skipped ({note})");
            }
        }
    }

    if pin_ok == Some(false) || remote_err.is_some() || update_available { 1 } else { 0 }
}

/// `kumi self-update [--check] [--dry-run] [--to <version>] [--from <path|url>]`.
pub fn command(a: &UpdateArgs<'_>) -> i32 {
    let current = SemVer::current();
    let dest = match target_exe(a.out) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("kumi self-update: {e}");
            return 1;
        }
    };

    // Determine target version: explicit --to > exact project pin > latest.
    // Range pins like `>=0.1.0` stay open to `latest` so `kumi self-update` inside a project
    // upgrades to newer compatible releases instead of re-downloading the minimum version.
    let mut pin_source: Option<String> = None;
    let mut pin_req: Option<VersionReq> = None;
    let mut wanted_ver: Option<String> = if let Some(to) = a.to {
        let cleaned = to.trim().strip_prefix('v').unwrap_or(to.trim());
        if cleaned != "latest"
            && let Err(e) = SemVer::parse(cleaned)
        {
            eprintln!("kumi self-update: {e}\n  fix: pass a version like `--to 0.2.0` or `--to latest`");
            return 2;
        }
        (cleaned != "latest").then(|| cleaned.to_string())
    } else if let Some(root) = a.root {
        match pinned_in_root(root) {
            Ok(Some((file, raw))) => match VersionReq::parse(&raw) {
                Ok(req) => {
                    pin_source = Some(format!("{file} ({raw})"));
                    let target = match req {
                        VersionReq::Exact(v) => Some(v.to_string()),
                        VersionReq::AtLeast(_) | VersionReq::Caret(_) | VersionReq::Wildcard { .. } => None,
                    };
                    pin_req = Some(req);
                    target
                }
                Err(e) => {
                    eprintln!("kumi self-update: {file}: {e}");
                    return 1;
                }
            },
            Ok(None) => None,
            Err(_) => None,
        }
    } else {
        None
    };

    let preview = a.check || a.dry_run;
    let from_str = a.from.map(|p| p.to_string_lossy().into_owned());
    let is_url = from_str.as_deref().is_some_and(|s| s.starts_with("http://") || s.starts_with("https://") || s.starts_with("file://"));

    // Local binary or local Kumi source checkout via `--from <path>`.
    if let Some(from_path) = a.from
        && !is_url
    {
        let candidate = if from_path.is_file() {
            from_path.to_path_buf()
        } else if from_path.join("crates/kumi/Cargo.toml").is_file() {
            if preview {
                let target_desc = format!("source checkout {}", from_path.display());
                print_preview(current, wanted_ver.as_deref(), &target_desc, &dest, pin_source.as_deref(), a.check, a.json);
                return if a.check { 1 } else { 0 };
            }
            let status = Command::new("cargo").args(["build", "--release", "--bin", "kumi"]).current_dir(from_path).status();
            match status {
                Ok(s) if s.success() => from_path.join("target/release/kumi"),
                Ok(s) => {
                    eprintln!("kumi self-update: cargo build failed (exit {:?}) in {}", s.code(), from_path.display());
                    return 1;
                }
                Err(e) => {
                    eprintln!("kumi self-update: cannot run cargo in {}: {e}", from_path.display());
                    return 1;
                }
            }
        } else {
            eprintln!(
                "kumi self-update: `{}` is neither a kumi binary nor a kumi source checkout\n  fix: pass a built `kumi` binary, a kumi repo folder, or a release URL",
                from_path.display()
            );
            return 2;
        };

        let (cand_ver, cand_line) = match probe_binary_version(&candidate) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("kumi self-update: {e}");
                return 1;
            }
        };
        if preview {
            let differs = cand_ver != current.to_string();
            print_preview(current, Some(&cand_ver), &candidate.display().to_string(), &dest, pin_source.as_deref(), a.check, a.json);
            return if a.check && differs { 1 } else { 0 };
        }
        return match install_binary(&candidate, &dest) {
            Ok((new_ver, _)) => {
                if a.json {
                    println!(
                        "{{\"ok\":true,\"from\":\"{current}\",\"to\":\"{new_ver}\",\"binary\":\"{}\",\"source\":\"{}\"}}",
                        dest.display(),
                        candidate.display()
                    );
                } else {
                    println!("kumi self-update: ok · {current} → {new_ver} ({cand_line}) · updated {}", dest.display());
                }
                0
            }
            Err(e) => {
                eprintln!("kumi self-update: {e}");
                1
            }
        };
    }

    // Remote release download (`--from https://...`, `KUMI_RELEASE_URL`, or compiled-in default).
    let base = release_base(from_str);
    if base.trim().is_empty() {
        eprintln!(
            "kumi self-update: no release URL is configured yet\n  fix: set KUMI_RELEASE_URL=<url> or pass `--from <local kumi binary, repo checkout, or URL>`"
        );
        return 1;
    }
    let triple = match platform_triple() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("kumi self-update: {e}");
            return 1;
        }
    };
    // If a range pin (Caret/Wildcard) is active and `latest` doesn't satisfy it, fall back to its suggested target.
    let latest_remote = if wanted_ver.is_none() { resolve_latest_stable(&base).ok() } else { None };
    if let (None, Some(req)) = (&wanted_ver, &pin_req)
        && let Some(lat) = latest_remote
        && !req.matches(lat)
    {
        wanted_ver = Some(req.suggested_target());
    }
    let archive = format!("kumi-{triple}.tar.gz");
    let (mut archive_url, mut sums_url) = release_download_urls(&base, wanted_ver.as_deref(), &archive);
    // On case-insensitive filesystems (e.g. macOS APFS), a local `tools/release.sh` folder holds
    // `LATEST` as a regular file and cannot also hold a `latest/download/` directory, so fall back
    // to the resolved `download/v<ver>/` path when `latest/download/SHA256SUMS` is absent.
    if wanted_ver.is_none()
        && let Some(lat) = latest_remote
        && let Some(path) = sums_url.strip_prefix("file://")
        && !Path::new(path).is_file()
    {
        let (ver_archive, ver_sums) = release_download_urls(&base, Some(&lat.to_string()), &archive);
        if ver_sums.strip_prefix("file://").is_some_and(|p| Path::new(p).is_file()) {
            archive_url = ver_archive;
            sums_url = ver_sums;
        }
    }

    if preview {
        let resolved_target = wanted_ver.clone().or_else(|| latest_remote.map(|v| v.to_string()));
        match fetch_bytes(&sums_url) {
            Ok(sums_bytes) => {
                let sums_text = String::from_utf8_lossy(&sums_bytes);
                if !manifest_has_entry(&sums_text, &archive) {
                    let target_label = resolved_target.as_deref().unwrap_or("latest");
                    print_unavailable_preview(
                        current,
                        target_label,
                        triple,
                        &format!("no release build for platform `{triple}` (missing `{archive}` in {sums_url})"),
                        &archive_url,
                        &dest,
                        a.json,
                        "build from source with `--from <kumi repo>` or `cargo install --path crates/kumi`",
                    );
                    return 1;
                }
                if let Err(err) = archive_exists(&archive_url) {
                    let target_label = resolved_target.as_deref().unwrap_or("latest");
                    print_unavailable_preview(
                        current,
                        target_label,
                        triple,
                        &format!("no release build for platform `{triple}` (tarball `{archive}` missing at {archive_url}: {err})"),
                        &archive_url,
                        &dest,
                        a.json,
                        "build from source with `--from <kumi repo>` or `cargo install --path crates/kumi`",
                    );
                    return 1;
                }
            }
            Err(e) if a.check || resolved_target.is_none() || base.starts_with("file://") => {
                let target_label = resolved_target.as_deref().unwrap_or("latest");
                let reason = match &resolved_target {
                    Some(v) => format!("release `v{v}` or its checksum manifest was not found at {sums_url} ({e})"),
                    None => format!("no release manifest found at {sums_url} ({e})"),
                };
                print_unavailable_preview(
                    current,
                    target_label,
                    triple,
                    &reason,
                    &archive_url,
                    &dest,
                    a.json,
                    "check KUMI_RELEASE_URL, pass `--to <version>`, or pass `--from <local kumi binary or repo>`",
                );
                return 1;
            }
            Err(_) => {}
        }
        let already = resolved_target.as_deref() == Some(current.to_string().as_str());
        print_preview(current, resolved_target.as_deref().or(Some("latest")), &archive_url, &dest, pin_source.as_deref(), a.check, a.json);
        return if a.check && !already { 1 } else { 0 };
    }

    let sums_bytes = match fetch_bytes(&sums_url) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("kumi self-update: {e}\n  fix: check your network, set KUMI_RELEASE_URL, or pass `--from <local kumi binary or repo>`");
            return 1;
        }
    };
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let archive_bytes = match fetch_bytes(&archive_url) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("kumi self-update: {e}");
            return 1;
        }
    };
    let sha = match verify_sha256(&archive_bytes, &sums_text, &archive) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("kumi self-update: {e}");
            return 1;
        }
    };

    let tmp_dir = match private_folder() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("kumi self-update: {e}");
            return 1;
        }
    };
    let tgz_path = tmp_dir.join(&archive);
    let result = (|| -> Result<(String, String), String> {
        std::fs::write(&tgz_path, &archive_bytes).map_err(|e| format!("cannot write archive: {e}"))?;
        let program = program_in(&tgz_path).map_err(|e| format!("`{archive}`: {e}"))?;
        let extracted = tmp_dir.join("kumi");
        std::fs::write(&extracted, program).map_err(|e| format!("cannot write the program: {e}"))?;
        install_binary(&extracted, &dest)
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    match result {
        Ok((new_ver, line)) => {
            if a.json {
                println!("{{\"ok\":true,\"from\":\"{current}\",\"to\":\"{new_ver}\",\"sha256\":\"{sha}\",\"binary\":\"{}\"}}", dest.display());
            } else {
                println!("kumi self-update: ok · {current} → {new_ver} ({line}) · sha256 {} · updated {}", &sha[..12], dest.display());
            }
            0
        }
        Err(e) => {
            eprintln!("kumi self-update: {e}");
            1
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn print_unavailable_preview(current: SemVer, target: &str, platform: &str, error: &str, source: &str, dest: &Path, json: bool, fix: &str) {
    if json {
        let mut out = format!("{{\"current\":\"{current}\",\"target\":");
        kumi_rt::json::str_into(&mut out, target);
        out.push_str(",\"platform\":");
        kumi_rt::json::str_into(&mut out, platform);
        out.push_str(",\"available\":false,\"error\":");
        kumi_rt::json::str_into(&mut out, error);
        out.push_str(",\"source\":");
        kumi_rt::json::str_into(&mut out, source);
        out.push_str(",\"binary\":");
        kumi_rt::json::str_into(&mut out, &dest.display().to_string());
        out.push_str(",\"written\":false}");
        println!("{out}");
    } else {
        eprintln!("kumi self-update: {error}\n  fix: {fix}");
    }
}

fn print_preview(current: SemVer, target: Option<&str>, source: &str, dest: &Path, pin: Option<&str>, check: bool, json: bool) {
    let target = target.unwrap_or("latest");
    let flag = if check { "--check" } else { "--dry-run" };
    if json {
        let mut out = format!("{{\"current\":\"{current}\",\"target\":");
        kumi_rt::json::str_into(&mut out, target);
        out.push_str(",\"source\":");
        kumi_rt::json::str_into(&mut out, source);
        out.push_str(",\"binary\":");
        kumi_rt::json::str_into(&mut out, &dest.display().to_string());
        out.push_str(",\"pin\":");
        match pin {
            Some(p) => kumi_rt::json::str_into(&mut out, p),
            None => out.push_str("null"),
        }
        out.push_str(",\"written\":false}");
        println!("{out}");
        return;
    }
    if let Some(p) = pin {
        println!("kumi self-update {flag}: project pin {p}");
    }
    println!("kumi self-update {flag}: current {current} → target {target} from {source} (binary: {}); nothing was written.", dest.display());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_and_requirements_match_as_documented() {
        let v = |s| SemVer::parse(s).unwrap();
        assert_eq!(v("0.2.1"), SemVer { major: 0, minor: 2, patch: 1 });
        assert_eq!(v("v1.4.0-rc.1"), SemVer { major: 1, minor: 4, patch: 0 });
        assert!(SemVer::parse("1.2").is_err());
        assert!(SemVer::parse("1.2.3.4").is_err());

        let exact = VersionReq::parse("0.2.1").unwrap();
        assert!(exact.matches(v("0.2.1")));
        assert!(!exact.matches(v("0.2.2")));

        let caret_zero = VersionReq::parse("^0.2.1").unwrap();
        assert!(caret_zero.matches(v("0.2.1")));
        assert!(caret_zero.matches(v("0.2.9")));
        assert!(!caret_zero.matches(v("0.2.0")));
        assert!(!caret_zero.matches(v("0.3.0")));

        let caret_one = VersionReq::parse("^1.2.0").unwrap();
        assert!(caret_one.matches(v("1.9.5")));
        assert!(!caret_one.matches(v("2.0.0")));
        assert!(!caret_one.matches(v("1.1.9")));

        let ge = VersionReq::parse(">=0.2.0").unwrap();
        assert!(ge.matches(v("0.2.0")));
        assert!(ge.matches(v("1.0.0")));
        assert!(!ge.matches(v("0.1.9")));

        let wild = VersionReq::parse("0.2.x").unwrap();
        assert!(wild.matches(v("0.2.0")));
        assert!(wild.matches(v("0.2.42")));
        assert!(!wild.matches(v("0.3.0")));
    }

    #[test]
    fn sha256_verification_accepts_matching_sum_and_rejects_mismatch() {
        let data = b"hello kumi binary";
        let sum = kumi_rt::sha::hex(&kumi_rt::sha::sha256(data));
        let manifest = format!("{sum}  kumi-linux-x86_64.tar.gz\n");
        assert_eq!(verify_sha256(data, &manifest, "kumi-linux-x86_64.tar.gz").unwrap(), sum);
        assert!(manifest_has_entry(&manifest, "kumi-linux-x86_64.tar.gz"));
        assert!(!manifest_has_entry(&manifest, "kumi-macos-aarch64.tar.gz"));
        assert!(verify_sha256(b"tampered", &manifest, "kumi-linux-x86_64.tar.gz").is_err());
        assert!(verify_sha256(data, &manifest, "other.tar.gz").is_err());
    }

    /// Pack `make`'s folder with the machine's `tar`, whose `extra` arguments name the entries.
    #[cfg(unix)]
    fn packed(name: &str, make: impl Fn(&Path), entries: &[&str]) -> (PathBuf, PathBuf) {
        let dir = private_folder().unwrap();
        let from = dir.join("from");
        std::fs::create_dir(&from).unwrap();
        make(&from);
        let archive = dir.join(format!("{name}.tar.gz"));
        // `-P` keeps `..` and a leading `/` in the names.
        let ok = Command::new("tar").arg("-czPf").arg(&archive).arg("-C").arg(&from).args(entries).status().unwrap().success();
        assert!(ok, "{name}");
        (dir, archive)
    }

    #[test]
    #[cfg(unix)]
    fn a_release_archive_gives_its_program_and_writes_nothing_else_anywhere() {
        let file = |p: PathBuf, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        // As releases are packed: at the top, and in one folder.
        let (a, top) = packed("top", |d| file(d.join("kumi"), "program"), &["kumi"]);
        let (b, folder) = packed("folder", |d| file(d.join("kumi-1.0.0-x/kumi"), "program"), &["kumi-1.0.0-x"]);
        assert_eq!(program_in(&top).unwrap(), b"program");
        assert_eq!(program_in(&folder).unwrap(), b"program");
        // An entry that climbs out is not made, whether or not the program is there too.
        let (c, slip) = packed(
            "slip",
            |d| {
                file(d.join("kumi"), "program");
                file(d.join("../slipped"), "bad");
            },
            &["kumi", "../slipped"],
        );
        std::fs::remove_file(c.join("slipped")).unwrap();
        assert_eq!(program_in(&slip).unwrap(), b"program");
        assert!(!c.join("slipped").exists() && !std::env::temp_dir().join("slipped").exists());
        // The program itself may be no link, be there twice, or lie outside.
        let (e, link) = packed("link", |d| std::os::unix::fs::symlink("/etc/passwd", d.join("kumi")).unwrap(), &["kumi"]);
        assert!(program_in(&link).unwrap_err().contains("not a file"), "{:?}", program_in(&link));
        let (f, two) = packed(
            "two",
            |d| {
                file(d.join("kumi"), "one");
                file(d.join("x/kumi"), "two");
            },
            &["kumi", "x"],
        );
        assert!(program_in(&two).unwrap_err().contains("more than one"));
        let (g, outside) = packed("outside", |d| file(d.join("../kumi"), "bad"), &["../kumi"]);
        assert!(program_in(&outside).unwrap_err().contains("no `kumi` program"));
        for dir in [a, b, c, e, f, g] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    #[cfg(unix)]
    fn the_updaters_folder_is_new_and_this_users_alone() {
        use std::os::unix::fs::PermissionsExt;
        let (a, b) = (private_folder().unwrap(), private_folder().unwrap());
        assert_ne!(a, b);
        for dir in [a, b] {
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            std::fs::remove_dir(dir).unwrap();
        }
    }

    #[test]
    fn a_download_over_https_stays_there_and_an_address_is_never_an_option() {
        let args = |url: &str| curl(url, "1").get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let https = args("HTTPS://example.com/x");
        assert!(https.windows(2).any(|w| w == ["--proto-redir", "=https"]), "{https:?}");
        assert!(args("http://example.com/x").windows(2).any(|w| w == ["--proto-redir", "=https,http"]));
        assert_eq!(args("-o/tmp/x")[args("x").len() - 2..], ["--url", "-o/tmp/x"]);
    }

    #[test]
    fn preview_refuses_when_platform_archive_is_missing_from_manifest() {
        let dir = std::env::temp_dir().join(format!("kumi-su-missing-plat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dl = dir.join("latest/download");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("LATEST"), "9.9.9\n").unwrap();
        // Write a manifest that intentionally omits the current platform's archive.
        std::fs::write(dl.join("SHA256SUMS"), "0000000000000000000000000000000000000000000000000000000000000000  kumi-plan9-sparc64.tar.gz\n").unwrap();
        let url = format!("file://{}", dir.display());
        let from_p = PathBuf::from(&url);
        let out_p = dir.join("kumi");
        let code_dry = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: false, dry_run: true, json: true });
        let code_chk = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: true, dry_run: false, json: true });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code_dry, 1, "--dry-run must exit 1 when current platform archive is missing from SHA256SUMS");
        assert_eq!(code_chk, 1, "--check must exit 1 when current platform archive is missing from SHA256SUMS");
    }

    #[test]
    fn preview_refuses_when_manifest_or_tarball_is_missing_instead_of_reporting_latest() {
        let dir = private_folder().unwrap();
        let url = format!("file://{}", dir.display());
        let from_p = PathBuf::from(&url);
        let out_p = dir.join("kumi");

        // 1. Missing SHA256SUMS altogether (404 / empty release dir): both --dry-run and --check exit 1.
        let code_dry_404 = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: false, dry_run: true, json: true });
        let code_chk_404 = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: true, dry_run: false, json: true });
        assert_eq!(code_dry_404, 1, "--dry-run must fail on missing release manifest instead of printing target latest");
        assert_eq!(code_chk_404, 1, "--check must fail on missing release manifest");

        // 2. SHA256SUMS lists the current platform archive, but the tarball itself is missing (404).
        let triple = platform_triple().unwrap();
        let dl = dir.join("latest/download");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("LATEST"), "9.9.9\n").unwrap();
        std::fs::write(dl.join("SHA256SUMS"), format!("0000000000000000000000000000000000000000000000000000000000000000  kumi-{triple}.tar.gz\n")).unwrap();
        let code_dry_tar = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: false, dry_run: true, json: true });
        let code_chk_tar = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: true, dry_run: false, json: true });
        assert_eq!(code_dry_tar, 1, "--dry-run must fail when platform tarball is missing");
        assert_eq!(code_chk_tar, 1, "--check must fail when platform tarball is missing");

        // 3. Once the tarball exists, --dry-run succeeds (0) and --check exits 1 (update 9.9.9 available).
        std::fs::write(dl.join(format!("kumi-{triple}.tar.gz")), b"placeholder").unwrap();
        let code_dry_ok = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: false, dry_run: true, json: true });
        let code_chk_avail = command(&UpdateArgs { root: None, to: None, from: Some(&from_p), out: Some(&out_p), check: true, dry_run: false, json: true });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code_dry_ok, 0, "--dry-run should succeed when manifest and tarball exist");
        assert_eq!(code_chk_avail, 1, "--check exits 1 when a newer version is available");
    }

    #[test]
    fn release_urls_format_tagged_and_latest_cleanly() {
        assert_eq!(
            release_download_urls("https://example.com/rel/", Some("0.3.1"), "kumi-linux-x86_64.tar.gz"),
            ("https://example.com/rel/download/v0.3.1/kumi-linux-x86_64.tar.gz".to_string(), "https://example.com/rel/download/v0.3.1/SHA256SUMS".to_string(),)
        );
        assert_eq!(
            release_download_urls("https://example.com/rel", None, "kumi-macos-aarch64.tar.gz"),
            ("https://example.com/rel/latest/download/kumi-macos-aarch64.tar.gz".to_string(), "https://example.com/rel/latest/download/SHA256SUMS".to_string(),)
        );
    }

    #[test]
    fn latest_stable_parser_handles_plain_redirect_and_github_json_and_skips_prereleases() {
        let v = |s| SemVer::parse(s).unwrap();
        assert_eq!(parse_latest_stable_tag("0.2.0\n").unwrap(), v("0.2.0"));
        assert_eq!(parse_latest_stable_tag("# latest stable\nv0.3.1\n").unwrap(), v("0.3.1"));
        assert_eq!(parse_latest_stable_tag("https://github.com/org/kumi/releases/tag/v0.4.2").unwrap(), v("0.4.2"));
        assert!(parse_latest_stable_tag("v0.5.0-rc.1").is_err(), "pre-release tags must not resolve as latest stable");
        assert!(parse_latest_stable_tag("https://github.com/org/kumi/releases/tag/v0.5.0-rc.1").is_err());

        let obj = r#"{"tag_name":"v0.2.4","prerelease":false,"draft":false}"#;
        assert_eq!(parse_latest_stable_tag(obj).unwrap(), v("0.2.4"));

        let arr = r#"[
            {"tag_name":"v0.3.0-rc.1","prerelease":true,"draft":false},
            {"tag_name":"v0.4.0","prerelease":false,"draft":true},
            {"tag_name":"v0.2.1","prerelease":false,"draft":false},
            {"tag_name":"v0.1.9","prerelease":false,"draft":false}
        ]"#;
        assert_eq!(parse_latest_stable_tag(arr).unwrap(), v("0.2.1"));
    }
}
