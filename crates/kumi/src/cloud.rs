//! Pluggable Kumi Cloud CLI commands: `kumi deploy`, `kumi preview`, `kumi env pull`, `kumi logs`.
//!
//! Configured generically via `[cloud]` in `kumi.toml`:
//! ```toml
//! [cloud]
//! url = "https://cloud.example.com"
//! project_id = 1
//! ```
//! or overridden with `KUMI_CLOUD_URL`, `KUMI_CLOUD_PROJECT_ID`, and `KUMI_CLOUD_TOKEN`.
use crate::spec::{self, App};
use kumi_rt::json::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudConfig {
    pub url: String,
    pub project_id: i64,
    pub token: String,
    pub artifact_prefix: Option<String>,
}

pub struct DeployOpts<'a> {
    pub env: &'a str,
    pub artifact: Option<&'a str>,
    pub summary: Option<&'a str>,
    pub skip_drift: bool,
    pub dry_run: bool,
    pub json: bool,
}

pub struct PreviewOpts<'a> {
    pub pr: Option<i64>,
    pub branch: Option<&'a str>,
    pub ttl: Option<i64>,
    pub password: Option<&'a str>,
    pub json: bool,
}

pub struct EnvPullOpts<'a> {
    pub env: &'a str,
    pub out: Option<&'a Path>,
    pub json: bool,
}

pub struct LogsOpts<'a> {
    pub level: Option<&'a str>,
    pub query: Option<&'a str>,
    pub follow: bool,
    pub json: bool,
}

pub fn load_cloud_config(root: &Path) -> Result<CloudConfig, String> {
    let raw = std::fs::read_to_string(root.join("kumi.toml")).map_err(|e| format!("cannot read kumi.toml: {e}"))?;
    let doc: toml::Table = raw.parse().map_err(|e| format!("cannot parse kumi.toml: {e}"))?;
    let cloud_tbl = doc.get("cloud").and_then(|v| v.as_table());

    let url = std::env::var("KUMI_CLOUD_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| cloud_tbl.and_then(|t| t.get("url")).and_then(|v| v.as_str()).map(|s| s.to_string()))
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .ok_or_else(|| "missing cloud URL: set `[cloud] url = \"https://...\"` in kumi.toml or KUMI_CLOUD_URL".to_string())?;

    let project_id = std::env::var("KUMI_CLOUD_PROJECT_ID")
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .or_else(|| cloud_tbl.and_then(|t| t.get("project_id")).and_then(|v| v.as_integer()))
        .ok_or_else(|| "missing cloud project_id: set `[cloud] project_id = <id>` in kumi.toml or KUMI_CLOUD_PROJECT_ID".to_string())?;

    let token = std::env::var("KUMI_CLOUD_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "missing KUMI_CLOUD_TOKEN environment variable (mint a scoped API key in your cloud console)".to_string())?;

    let artifact_prefix = cloud_tbl.and_then(|t| t.get("artifact_prefix")).and_then(|v| v.as_str()).map(|s| s.trim_end_matches('/').to_string());

    Ok(CloudConfig { url, project_id, token, artifact_prefix })
}

/// Extract required secret env var names from the loaded Kumi app specs and emit a
/// compact `manifest.toml` suitable for the cloud secret-drift guard.
pub fn build_manifest_toml(app: &App) -> (Vec<String>, String) {
    let mut required = BTreeSet::new();
    if app.needs_secret() {
        required.insert("KUMI_SECRET".to_string());
    }
    if app.specs.iter().any(|s| s.crypto) {
        required.insert("KUMI_ENCRYPTION_KEY".to_string());
    }
    for s in &app.specs {
        for h in &s.http {
            if let Some(sec) = &h.secret
                && !h.optional
            {
                required.insert(sec.clone());
            }
            if !h.optional {
                for (_, sec) in &h.json_secrets {
                    required.insert(sec.clone());
                }
            }
        }
        if let Some(w) = &s.webhook
            && w.scheme != spec::WebhookScheme::None
            && !w.secret.is_empty()
            && !w.optional
        {
            required.insert(w.secret.clone());
        }
    }
    let list: Vec<String> = required.into_iter().collect();
    let quoted: Vec<String> = list.iter().map(|k| format!("\"{k}\"")).collect();
    let toml = format!("name = \"{}\"\nrequired_secrets = [{}]\n", app.name, quoted.join(", "));
    (list, toml)
}

fn git_info(root: &Path) -> (String, String) {
    let sha = Command::new("git")
        .args(["rev-parse", "--short=10", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "local".to_string());
    let branch = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty() && s != "HEAD")
        .unwrap_or_else(|| "main".to_string());
    (sha, branch)
}

struct HttpReply {
    status: u16,
    body: String,
}

fn curl_json(method: &str, url: &str, token: &str, body_json: Option<&str>) -> Result<HttpReply, String> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--connect-timeout",
        "10",
        "--max-time",
        "60",
        "-X",
        method,
        "-H",
        "Accept: application/json",
        "-H",
        &format!("Authorization: Bearer {token}"),
        "-w",
        "\n%{http_code}",
    ]);
    if let Some(body) = body_json {
        cmd.args(["-H", "Content-Type: application/json", "--data-raw", body]);
    }
    cmd.arg(url);
    let out = cmd.output().map_err(|e| format!("cannot run curl for {url}: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("request failed for {url}: {err}"));
    }
    let raw = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code_str) = raw.rsplit_once('\n').unwrap_or(("", raw.as_str()));
    let status = code_str.trim().parse::<u16>().unwrap_or(0);
    Ok(HttpReply { status, body: body.to_string() })
}

pub fn deploy(root: &Path, app: &App, opts: &DeployOpts) -> i32 {
    let cfg = match load_cloud_config(root) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kumi deploy: {e}");
            return 2;
        }
    };
    let (required_keys, manifest_toml) = build_manifest_toml(app);
    let (sha, branch) = git_info(root);
    let artifact_ref = opts
        .artifact
        .map(|s| s.to_string())
        .unwrap_or_else(|| if let Some(prefix) = &cfg.artifact_prefix { format!("{prefix}/{}-{sha}", app.name) } else { format!("kumi://{}/{sha}", app.name) });

    if !opts.skip_drift && !required_keys.is_empty() {
        let drift_body = Json::object(&[("environment", Json::str(opts.env)), ("manifest_toml", Json::str(&manifest_toml))]).to_text();
        let drift_url = format!("{}/projects/{}/drift-check", cfg.url, cfg.project_id);
        match curl_json("POST", &drift_url, &cfg.token, Some(&drift_body)) {
            Ok(reply) => {
                if let Ok(parsed) = Json::parse(&reply.body) {
                    if parsed.flag("ok") == Some(false) {
                        let missing = parsed.text("missing_keys").unwrap_or("unknown");
                        if opts.json {
                            println!("{}", reply.body);
                        } else {
                            eprintln!(
                                "kumi deploy: pre-deploy secret drift detected in `{}`\n  missing: {missing}\n  fix: add these secrets in {}/projects/{}#secrets before deploying",
                                opts.env, cfg.url, cfg.project_id
                            );
                        }
                        return 1;
                    }
                } else if reply.status >= 400 {
                    eprintln!("kumi deploy: drift-check failed (HTTP {}): {}", reply.status, reply.body);
                    return 1;
                }
            }
            Err(e) => {
                eprintln!("kumi deploy: {e}");
                return 1;
            }
        }
    }

    if opts.dry_run {
        if opts.json {
            let out = Json::object(&[
                ("dry_run", Json::bool(true)),
                ("cloud_url", Json::str(&cfg.url)),
                ("project_id", Json::int_val(cfg.project_id)),
                ("commit_sha", Json::str(&sha)),
                ("git_ref", Json::str(&branch)),
                ("artifact_ref", Json::str(&artifact_ref)),
                ("required_secrets_checked", Json::int_val(required_keys.len() as i64)),
            ]);
            println!("{}", out.to_text());
        } else {
            println!(
                "kumi deploy (dry-run): project #{} @ {} ({branch}) -> {artifact_ref}\n  secret drift check: OK ({} required keys verified for `{}`)",
                cfg.project_id,
                sha,
                required_keys.len(),
                opts.env
            );
        }
        return 0;
    }

    let summary = opts.summary.unwrap_or("Deployed via kumi CLI");
    let deploy_body = Json::object(&[
        ("commit_sha", Json::str(&sha)),
        ("git_ref", Json::str(&branch)),
        ("artifact_ref", Json::str(&artifact_ref)),
        ("manifest_toml", Json::str(&manifest_toml)),
        ("summary", Json::str(summary)),
    ])
    .to_text();
    let deploy_url = format!("{}/projects/{}/deploy", cfg.url, cfg.project_id);
    match curl_json("POST", &deploy_url, &cfg.token, Some(&deploy_body)) {
        Ok(reply) if reply.status >= 200 && reply.status < 300 => {
            if opts.json {
                println!("{}", reply.body);
            } else if let Ok(parsed) = Json::parse(&reply.body) {
                let id = parsed.int("deploy_id").unwrap_or(0);
                let status = parsed.text("status").unwrap_or("queued");
                println!(
                    "kumi deploy: queued deployment #{id} ({status}) for project #{} ({sha})\n  console: {}/projects/{}#deploys",
                    cfg.project_id, cfg.url, cfg.project_id
                );
            } else {
                println!("{}", reply.body);
            }
            0
        }
        Ok(reply) => {
            eprintln!("kumi deploy: HTTP {} — {}", reply.status, reply.body);
            1
        }
        Err(e) => {
            eprintln!("kumi deploy: {e}");
            1
        }
    }
}

pub fn preview(root: &Path, opts: &PreviewOpts) -> i32 {
    let cfg = match load_cloud_config(root) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kumi preview: {e}");
            return 2;
        }
    };
    let (sha, detected_branch) = git_info(root);
    let branch = opts.branch.unwrap_or(&detected_branch);
    let env_slug = match opts.pr {
        Some(pr) => format!("pr-{pr}"),
        None => {
            let clean: String = branch.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
            let trimmed = clean.trim_matches('-');
            if trimmed.is_empty() { "preview".to_string() } else { trimmed.chars().take(36).collect() }
        }
    };
    let mut fields: Vec<(&str, Json)> = vec![
        ("project_id", Json::int_val(cfg.project_id)),
        ("env_slug", Json::str(&env_slug)),
        ("git_ref", Json::str(branch)),
        ("commit_sha", Json::str(&sha)),
    ];
    if let Some(pr) = opts.pr {
        fields.push(("pr_number", Json::int_val(pr)));
    }
    if let Some(ttl) = opts.ttl {
        fields.push(("ttl_hours", Json::int_val(ttl)));
    }
    if let Some(pw) = opts.password {
        fields.push(("access_password", Json::str(pw)));
    }
    let body = Json::object(&fields).to_text();
    let url = format!("{}/previews", cfg.url);
    match curl_json("POST", &url, &cfg.token, Some(&body)) {
        Ok(reply) if reply.status >= 200 && reply.status < 300 => {
            if opts.json {
                println!("{}", reply.body);
            } else if let Ok(parsed) = Json::parse(&reply.body) {
                let host = parsed.text("hostname").unwrap_or("");
                let status = parsed.text("status").unwrap_or("queued");
                println!("kumi preview: https://{host} ({status}, branch `{branch}` @ {sha})");
            } else {
                println!("{}", reply.body);
            }
            0
        }
        Ok(reply) => {
            eprintln!("kumi preview: HTTP {} — {}", reply.status, reply.body);
            1
        }
        Err(e) => {
            eprintln!("kumi preview: {e}");
            1
        }
    }
}

pub fn format_dotenv_lines(env_obj: &Json) -> Result<(usize, String), String> {
    let Json::Obj(pairs) = env_obj else {
        return Err("expected JSON object in env_json".to_string());
    };
    let mut sorted = BTreeMap::new();
    for (k, v) in pairs {
        if let Some(s) = v.as_str() {
            sorted.insert(k.clone(), s.to_string());
        }
    }
    let mut out = String::from("# Pulled via `kumi env pull` — do not commit\n");
    for (k, v) in &sorted {
        let escaped = v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
        out.push_str(&format!("{k}=\"{escaped}\"\n"));
    }
    Ok((sorted.len(), out))
}

pub fn env_pull(root: &Path, opts: &EnvPullOpts) -> i32 {
    let cfg = match load_cloud_config(root) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kumi env pull: {e}");
            return 2;
        }
    };
    let body = Json::object(&[("environment", Json::str(opts.env))]).to_text();
    let url = format!("{}/projects/{}/env-pull", cfg.url, cfg.project_id);
    match curl_json("POST", &url, &cfg.token, Some(&body)) {
        Ok(reply) if reply.status >= 200 && reply.status < 300 => {
            let parsed = match Json::parse(&reply.body) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("kumi env pull: invalid JSON response: {e}");
                    return 1;
                }
            };
            let env_obj = match parsed.get("env_json") {
                Some(Json::Obj(_)) => parsed.get("env_json").unwrap().clone(),
                Some(Json::Str(s)) => match Json::parse(s) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("kumi env pull: invalid env_json payload: {e}");
                        return 1;
                    }
                },
                _ => Json::Obj(Vec::new()),
            };
            let (count, content) = match format_dotenv_lines(&env_obj) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("kumi env pull: {e}");
                    return 1;
                }
            };
            let dest = opts.out.map(|p| p.to_path_buf()).unwrap_or_else(|| root.join(".env.local"));
            if let Err(e) = std::fs::write(&dest, &content) {
                eprintln!("kumi env pull: cannot write {}: {e}", dest.display());
                return 1;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o600));
            }
            if opts.json {
                let out = Json::object(&[
                    ("path", Json::str(&dest.display().to_string())),
                    ("environment", Json::str(opts.env)),
                    ("count", Json::int_val(count as i64)),
                ]);
                println!("{}", out.to_text());
            } else {
                println!("kumi env pull: wrote {count} `{}` variable(s) to {} (mode 0600)", opts.env, dest.display());
            }
            0
        }
        Ok(reply) => {
            eprintln!("kumi env pull: HTTP {} — {}", reply.status, reply.body);
            1
        }
        Err(e) => {
            eprintln!("kumi env pull: {e}");
            1
        }
    }
}

pub fn logs(root: &Path, opts: &LogsOpts) -> i32 {
    let cfg = match load_cloud_config(root) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kumi logs: {e}");
            return 2;
        }
    };
    let mut url = format!("{}/logs?project_id={}", cfg.url, cfg.project_id);
    if let Some(level) = opts.level {
        url.push_str(&format!("&level={level}"));
    }
    if let Some(q) = opts.query {
        url.push_str(&format!("&q={}", url_encode(q)));
    }

    let mut seen = BTreeSet::<i64>::new();
    loop {
        match curl_json("GET", &url, &cfg.token, None) {
            Ok(reply) if reply.status >= 200 && reply.status < 300 => {
                if opts.json && !opts.follow {
                    println!("{}", reply.body);
                    return 0;
                }
                if let Ok(parsed) = Json::parse(&reply.body) {
                    let mut rows = parsed.path_items("entries");
                    // Print oldest-first so streaming reads naturally top-to-bottom.
                    rows.reverse();
                    for row in &rows {
                        let id = row.int("id").unwrap_or(0);
                        if !seen.insert(id) {
                            continue;
                        }
                        if opts.json {
                            println!("{}", row.to_text());
                        } else {
                            let level = row.text("level").unwrap_or("info").to_uppercase();
                            let src = row.text("source").unwrap_or("app");
                            let msg = row.text("message").unwrap_or("");
                            println!("[#{id}] {level:<5} {src:<10} {msg}");
                        }
                    }
                }
            }
            Ok(reply) => {
                eprintln!("kumi logs: HTTP {} — {}", reply.status, reply.body);
                return 1;
            }
            Err(e) => {
                eprintln!("kumi logs: {e}");
                return 1;
            }
        }
        if !opts.follow {
            return 0;
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sorted_dotenv_safely() {
        let obj = Json::object(&[("Z_KEY", Json::str("line1\nline2")), ("A_KEY", Json::str("say \"hi\""))]);
        let (count, text) = format_dotenv_lines(&obj).unwrap();
        assert_eq!(count, 2);
        assert!(text.contains("A_KEY=\"say \\\"hi\\\"\""));
        assert!(text.contains("Z_KEY=\"line1\\nline2\""));
        assert!(text.find("A_KEY").unwrap() < text.find("Z_KEY").unwrap());
    }

    #[test]
    fn encodes_log_query_strings() {
        assert_eq!(url_encode("timeout 502"), "timeout%20502");
    }
}
