//! The parts of a spec that belong to capabilities beyond the core: the hosts under
//! `[effects] http`, the answers an example gives its script's requests, and what a body's
//! calls to `cx.http` say when their address is written out.
use super::body::{Kind, lex};
use super::{ExampleHttpAnswer, HttpHost, WebhookScheme, WebhookSpec};
use crate::diag::Diags;
use toml::{Table, Value};

const HOST_FORMS: &str = "write a host name, or a table: http = [\"hooks.example.org\", { host = \"api.example.com\", secret = \"EXAMPLE_KEY\" }]. A table may also hold header = \"x-api-key\" (the header the secret is sent in; authorization: Bearer when left out), basic = true (send secret as HTTP Basic auth: Authorization: Basic base64(secret)), url_secret = true (substitute `{secret}` in the URL path/query on the wire), json_secrets = { \"configuration.account_key\" = \"SECRET_ENV\" } (inject secrets into JSON body paths on the wire), headers = [\"x-request-id\"] (headers the body may set), answer = { status = 200, body = \"{}\" } (what tests are answered), bearer = true (the body may send a token this host gave out: cx.http.bearer(&token)), raw_authorization = true (the body may send a raw Authorization header: cx.http.authorization(&value)), field = \"client_secret\" (the secret is a field of form posts, not a header), timeout_secs = 60 (1 to 300, default 10), max_bytes = 20000000 (1024 to 50000000, default 1048576), user_agent = \"MyBot/1.0\", follow_redirects = true, upgrade_http = true (under \"*\", upgrade http:// URLs to https://), allow_http = true (under \"*\", allow plain http:// on read-only GETs and redirects with SSRF guard active), allow_private = true (on a named host, allow private/Tailscale addresses and plain http://) and optional = true";

fn host_env_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !name.starts_with("KUMI_")
}

fn host_name_ok(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with(['-', '.'])
        && !h.ends_with(['-', '.'])
        && h.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
}

fn answer_of(v: &Value) -> Option<(i64, String)> {
    let Value::Table(t) = v else { return None };
    if t.keys().any(|k| k != "status" && k != "body") {
        return None;
    }
    let status = t.get("status")?.as_integer().filter(|n| *n == 0 || (100..=599).contains(n))?;
    let body = match t.get("body") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    Some((status, body))
}

fn example_answer_of(v: &Value) -> Option<ExampleHttpAnswer> {
    let Value::Table(t) = v else { return None };
    if t.keys().any(|k| k != "status" && k != "body" && k != "headers" && k != "error") {
        return None;
    }
    let status = t.get("status")?.as_integer().filter(|n| *n == 0 || (100..=599).contains(n))?;
    let body = match t.get("body") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    let error = match t.get("error") {
        None => String::new(),
        Some(Value::String(e)) if status == 0 && kumi_rt::outbound::HTTP_ERROR_KINDS.contains(&e.as_str()) => e.clone(),
        Some(_) => return None,
    };
    let mut headers = Vec::new();
    if let Some(hv) = t.get("headers") {
        let Value::Table(ht) = hv else { return None };
        for (k, val) in ht {
            let s = val.as_str()?;
            headers.push((k.to_ascii_lowercase(), s.to_string()));
        }
    }
    Some(ExampleHttpAnswer { status, body, headers, error })
}

/// `http` under `[effects]`: the hosts a script may send requests to.
pub fn http_hosts(effects: &Table, file: &str, d: &mut Diags) -> Vec<HttpHost> {
    let mut out: Vec<HttpHost> = Vec::new();
    let list = match effects.get("http") {
        None => return out,
        Some(Value::Array(list)) => list,
        Some(_) => {
            d.fix("E041", file, "`http` in [effects] must be a list of hosts", HOST_FORMS);
            return out;
        }
    };
    for item in list {
        let mut h = HttpHost {
            host: String::new(),
            secret: None,
            header: None,
            answer: (200, "{}".to_string()),
            headers: Vec::new(),
            bearer: false,
            field: None,
            timeout_secs: None,
            max_bytes: None,
            optional: false,
            user_agent: None,
            follow_redirects: false,
            basic: false,
            raw_authorization: false,
            upgrade_http: false,
            allow_http: false,
            allow_private: false,
            json_secrets: Vec::new(),
        };
        let mut url_secret = false;
        match item {
            Value::String(s) => h.host = s.clone(),
            Value::Table(t) => {
                if let Some(k) = t.keys().find(|k| {
                    ![
                        "host",
                        "host_env",
                        "secret",
                        "header",
                        "answer",
                        "headers",
                        "bearer",
                        "field",
                        "timeout_secs",
                        "max_bytes",
                        "optional",
                        "user_agent",
                        "follow_redirects",
                        "basic",
                        "url_secret",
                        "raw_authorization",
                        "upgrade_http",
                        "allow_http",
                        "allow_private",
                        "json_secrets",
                    ]
                    .contains(&k.as_str())
                }) {
                    d.fix("E041", file, format!("unknown key `{k}` in an http entry"), HOST_FORMS);
                }
                let text = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
                if let Some(Value::Table(ht)) = t.get("host") {
                    let hint = ht.get("env").and_then(|v| v.as_str()).unwrap_or("API_HOST");
                    d.fix(
                        "E041",
                        file,
                        "`host` in an http entry must be a host name string, not a table",
                        format!("use `host_env = \"{hint}\"` for an environment-configured host"),
                    );
                }
                let raw_host = text("host");
                let host_env = text("host_env");
                if raw_host.is_some() && host_env.is_some() {
                    d.fix(
                        "E041",
                        file,
                        "an http entry cannot set both `host` and `host_env`",
                        "set either a literal `host = \"api.example.com\"` or an environment variable `host_env = \"API_HOST\"`",
                    );
                }
                if let Some(env_name) = host_env {
                    if !host_env_name(&env_name) {
                        d.fix(
                            "E041",
                            file,
                            format!("http entry `host_env = \"{env_name}\"` is not a valid environment variable name"),
                            "use UPPER_SNAKE_CASE not starting with `KUMI_` (for example `host_env = \"SEARCH_HOST\"`)",
                        );
                        continue;
                    }
                    h.host = format!("{}{env_name}", kumi_rt::outbound::ENV_HOST_PREFIX);
                } else {
                    h.host = raw_host.unwrap_or_default();
                }
                h.secret = text("secret");
                h.header = text("header");
                h.field = text("field");
                if let Some(v) = t.get("answer") {
                    match answer_of(v) {
                        Some(a) => h.answer = a,
                        None => d.fix(
                            "E041",
                            file,
                            format!("http entry `{}`: cannot read `answer`", h.host),
                            "write answer = { status = 200, body = \"{}\" }: status is 0 (no answer came) or 100 to 599, body is text and may be left out",
                        ),
                    }
                }
                match t.get("headers") {
                    None => {}
                    Some(Value::Array(list)) if list.iter().all(|v| v.is_str()) => {
                        h.headers = list.iter().filter_map(|v| v.as_str()).map(str::to_string).collect()
                    }
                    Some(_) => d.fix("E041", file, "`headers` in an http entry must be a list of header names", HOST_FORMS),
                }
                match t.get("bearer") {
                    None => {}
                    Some(Value::Boolean(b)) => h.bearer = *b,
                    Some(_) => d.fix("E041", file, "`bearer` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("optional") {
                    None => {}
                    Some(Value::Boolean(b)) => h.optional = *b,
                    Some(_) => d.fix("E041", file, "`optional` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("follow_redirects") {
                    None => {}
                    Some(Value::Boolean(b)) => h.follow_redirects = *b,
                    Some(_) => d.fix("E041", file, "`follow_redirects` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("basic") {
                    None => {}
                    Some(Value::Boolean(b)) => h.basic = *b,
                    Some(_) => d.fix("E041", file, "`basic` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("url_secret") {
                    None => {}
                    Some(Value::Boolean(b)) => url_secret = *b,
                    Some(_) => d.fix("E041", file, "`url_secret` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("raw_authorization") {
                    None => {}
                    Some(Value::Boolean(b)) => h.raw_authorization = *b,
                    Some(_) => d.fix("E041", file, "`raw_authorization` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("upgrade_http") {
                    None => {}
                    Some(Value::Boolean(b)) => h.upgrade_http = *b,
                    Some(_) => d.fix("E041", file, "`upgrade_http` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("allow_http") {
                    None => {}
                    Some(Value::Boolean(b)) => h.allow_http = *b,
                    Some(_) => d.fix("E041", file, "`allow_http` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("allow_private") {
                    None => {}
                    Some(Value::Boolean(b)) => h.allow_private = *b,
                    Some(_) => d.fix("E041", file, "`allow_private` in an http entry must be true or false", HOST_FORMS),
                }
                match t.get("json_secrets") {
                    None => {}
                    Some(Value::Table(jt)) if !jt.is_empty() => {
                        for (path, val) in jt {
                            let path_ok = !path.is_empty()
                                && path.len() <= 128
                                && path.split('.').count() <= 16
                                && path.split('.').all(|seg| !seg.is_empty() && seg.bytes().all(|b| (0x21..0x7f).contains(&b) && b != b'.'));
                            let Some(sec) = val.as_str() else {
                                d.fix(
                                    "E041",
                                    file,
                                    format!("http entry `{}`: `json_secrets.{path}` must be a secret environment variable name string", h.host),
                                    "write json_secrets = { \"configuration.account_key\" = \"AZURE_RECORDINGS_ACCOUNT_KEY\" }",
                                );
                                continue;
                            };
                            let sec_ok = !sec.is_empty()
                                && sec.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                                && !sec.starts_with(|c: char| c.is_ascii_digit())
                                && !sec.starts_with("KUMI_");
                            if !path_ok {
                                d.fix(
                                    "E041",
                                    file,
                                    format!("http entry `{}`: `json_secrets` path `{path}` is not a valid dot-separated JSON field path", h.host),
                                    "use non-empty dot-separated keys (for example \"api_key\" or \"configuration.account_key\")",
                                );
                                continue;
                            }
                            if !sec_ok {
                                d.fix(
                                    "E041",
                                    file,
                                    format!("http entry `{}`: `{sec}` cannot name a secret in `json_secrets`", h.host),
                                    "secret is the name of an environment variable, in capitals, digits and underscores, not starting with KUMI_",
                                );
                                continue;
                            }
                            h.json_secrets.push((path.clone(), sec.to_string()));
                        }
                        h.json_secrets.sort_by(|a, b| a.0.cmp(&b.0));
                    }
                    Some(_) => d.fix(
                        "E041",
                        file,
                        "`json_secrets` in an http entry must be a non-empty table mapping JSON paths to secret env var names",
                        "write json_secrets = { \"configuration.account_key\" = \"AZURE_RECORDINGS_ACCOUNT_KEY\" }",
                    ),
                }
                match t.get("user_agent") {
                    None => {}
                    Some(Value::String(ua)) if !ua.is_empty() && ua.len() <= 200 && ua.bytes().all(|b| (0x20..0x7f).contains(&b)) => {
                        h.user_agent = Some(ua.clone());
                    }
                    Some(_) => d.fix(
                        "E041",
                        file,
                        format!("http entry `{}`: `user_agent` must be a non-empty printable ASCII string of at most 200 characters", h.host),
                        "write user_agent = \"MyAppBot/1.0 (+https://example.com/bot)\"",
                    ),
                }
                match t.get("timeout_secs") {
                    None => {}
                    Some(Value::Integer(n)) if (1..=300).contains(n) => h.timeout_secs = Some(*n as u64),
                    Some(_) => d.fix(
                        "E041",
                        file,
                        format!("http entry `{}`: `timeout_secs` must be a whole number from 1 to 300", h.host),
                        "write timeout_secs = 60 (seconds, from 1 to 300; default 10)",
                    ),
                }
                match t.get("max_bytes") {
                    None => {}
                    Some(Value::Integer(n)) if (1024..=50_000_000).contains(n) => h.max_bytes = Some(*n as usize),
                    Some(_) => d.fix(
                        "E041",
                        file,
                        format!("http entry `{}`: `max_bytes` must be a whole number from 1024 to 50000000", h.host),
                        "write max_bytes = 20000000 (bytes, from 1024 to 50000000; default 1048576)",
                    ),
                }
                for k in ["host", "host_env", "secret", "header", "field"] {
                    if k == "host" && matches!(t.get(k), Some(Value::Table(_))) {
                        continue;
                    }
                    if t.get(k).is_some_and(|v| !v.is_str()) {
                        d.fix("E041", file, format!("`{k}` in an http entry must be a string"), HOST_FORMS);
                    }
                }
            }
            _ => {
                d.fix("E041", file, "an http entry must be a host name or a table", HOST_FORMS);
                continue;
            }
        }
        // Any host: the addresses the app's users registered. It carries no secret, since
        // there is no one host to send one to.
        if h.host == kumi_rt::outbound::ANY_HOST {
            if h.allow_private {
                d.fix(
                    "E041",
                    file,
                    "`allow_private = true` cannot be used with host \"*\"",
                    "declare each private or Tailscale host by name (for example `{ host = \"100.64.0.10\", allow_private = true }` or `{ host = \"node1.tailnet.ts.net\", allow_private = true }`)",
                );
                h.allow_private = false;
            }
            if h.secret.is_some() || h.header.is_some() || !h.json_secrets.is_empty() {
                d.fix(
                    "E041",
                    file,
                    "the http entry for any host (\"*\") cannot carry a secret",
                    "a secret goes to one host: declare that host by name with its secret. The \"*\" entry is for addresses the app's users registered, such as their webhook endpoints",
                );
                h.secret = None;
                h.header = None;
                h.json_secrets.clear();
            }
        } else if let Some(name) = h.host.strip_prefix(kumi_rt::outbound::HOST_LIST_PREFIX) {
            if !matches!(item, Value::String(_)) || !host_env_name(name) {
                d.fix(
                    "E041",
                    file,
                    "an env: host list needs a bare environment variable name and no host options",
                    r#"write http = ["env:WEBHOOK_HOSTS"] with an uppercase name outside KUMI_"#,
                );
                continue;
            }
        } else if h.host.starts_with(kumi_rt::outbound::ENV_HOST_PREFIX) {
            // Already validated above as a `host_env` env var name.
        } else if !host_name_ok(&h.host) {
            d.fix(
                "E041",
                file,
                format!("http entry `{}` is not a host name", h.host),
                "a host is lower-case letters, digits, dots and hyphens, with no scheme, port or path: \"api.example.com\" (127.0.0.1 and localhost may be reached over plain http, every other host over https only)",
            );
            continue;
        }
        if out.iter().any(|x| x.host == h.host) {
            d.fix("E041", file, format!("http lists `{}` twice", h.host), "keep one entry per host");
            continue;
        }
        if let Some(s) = &h.secret {
            let ok =
                !s.is_empty() && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') && !s.starts_with(|c: char| c.is_ascii_digit());
            if !ok || s.starts_with("KUMI_") {
                d.fix(
                    "E041",
                    file,
                    format!("http entry `{}`: `{s}` cannot name a secret", h.host),
                    "secret is the name of an environment variable, in capitals, digits and underscores, not starting with KUMI_: secret = \"EXAMPLE_KEY\". The server reads it at start; the value never appears in a spec or a body",
                );
                h.secret = None;
            }
        }
        if let Some(name) = &h.header {
            let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !ok || h.secret.is_none() || ["content-type", "content-length", "host", "idempotency-key"].contains(&name.as_str()) {
                d.fix(
                    "E041",
                    file,
                    format!("http entry `{}`: cannot use header `{name}`", h.host),
                    "header names the header the secret is sent in, in lower case (header = \"x-api-key\"), and needs a secret next to it; leave it out for authorization: Bearer <secret>",
                );
                h.header = None;
            }
        }
        // A secret that is a form field: the way an OAuth client is told to send its own.
        if let Some(name) = &h.field {
            let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !ok || h.secret.is_none() || h.header.is_some() {
                d.fix(
                    "E041",
                    file,
                    format!("http entry `{}`: cannot use field `{name}`", h.host),
                    "field names the form field the secret is sent as with cx.http.post_form, in lower case (field = \"client_secret\"); it needs a secret next to it and no header, and the secret then goes with form posts only",
                );
                h.field = None;
            }
        }
        // Secret placed in the URL path or query via `{secret}` (substituted only on the wire).
        if url_secret {
            if h.secret.is_none() || h.header.is_some() || h.field.is_some() || h.basic || h.host == kumi_rt::outbound::ANY_HOST {
                d.fix(
                    "E041",
                    file,
                    format!("http entry `{}`: cannot use `url_secret = true`", h.host),
                    "url_secret = true substitutes `{secret}` in the URL path or query at send time without storing or logging the secret; it needs a named host (or host_env) with `secret` and no `header`, `field`, or `basic`",
                );
            } else {
                h.header = Some(kumi_rt::outbound::URL_SECRET.to_string());
            }
        }
        // HTTP Basic auth (`Authorization: Basic <base64(secret)>`), e.g. for OAuth client_id:client_secret.
        if h.basic && (h.secret.is_none() || h.header.is_some() || h.field.is_some() || h.host == kumi_rt::outbound::ANY_HOST) {
            d.fix(
                "E041",
                file,
                format!("http entry `{}`: cannot use `basic = true`", h.host),
                "basic = true sends the host's secret as `Authorization: Basic <base64(secret)>` (for `client_id:client_secret` OAuth endpoints); it needs a named host with `secret` and no `header` or `field`",
            );
            h.basic = false;
        }
        // A token the host gave out goes back to that host only. When `secret` is also set
        // (without `header`/`field`), a call with `.bearer(&tok)` uses that token and a call
        // without `.bearer(...)` falls back to the host's `secret`.
        if h.bearer && h.host == kumi_rt::outbound::ANY_HOST {
            d.fix(
                "E041",
                file,
                format!("http entry `{}`: cannot have bearer = true", h.host),
                "bearer = true lets the body send a token this host gave out as authorization: Bearer <token> (cx.http.bearer(&token).get(url)). It needs a host by name, not \"*\"; for user-configured webhook URLs, declare a custom header instead (e.g. `headers = [\"x-webhook-secret\"]`) with `cx.http.header(...)`",
            );
            h.bearer = false;
        }
        if h.raw_authorization && h.host == kumi_rt::outbound::ANY_HOST {
            d.fix(
                "E041",
                file,
                format!("http entry `{}`: cannot have raw_authorization = true", h.host),
                "raw_authorization = true lets the body send a raw Authorization header (cx.http.authorization(&value)). It needs a host by name, not \"*\"",
            );
            h.raw_authorization = false;
        }
        if h.upgrade_http && h.host != kumi_rt::outbound::ANY_HOST {
            d.fix(
                "E041",
                file,
                format!("http entry `{}`: `upgrade_http = true` is only for host = \"*\"", h.host),
                "use `upgrade_http = true` on `{ host = \"*\", upgrade_http = true }` to transparently upgrade user-supplied `http://` URLs to `https://`",
            );
            h.upgrade_http = false;
        }
        if h.allow_http && h.host != kumi_rt::outbound::ANY_HOST {
            d.fix(
                "E041",
                file,
                format!("http entry `{}`: `allow_http = true` is only for host = \"*\"", h.host),
                "use `allow_http = true` on `{ host = \"*\", allow_http = true }` to permit plain `http://` on read-only GETs and redirects (for a named internal host, use `allow_private = true`)",
            );
            h.allow_http = false;
        }
        if h.allow_http && h.upgrade_http {
            d.fix(
                "E041",
                file,
                "http entry `*`: cannot set both `upgrade_http = true` and `allow_http = true`",
                "pick `upgrade_http = true` to rewrite `http://` to `https://`, or `allow_http = true` to permit plain `http://` GETs as-is",
            );
            h.upgrade_http = false;
        }
        // What a body may never set: what carries a credential, and what the request's own
        // shape decides. Note: a custom `header` declared alongside `secret` on a named host
        // MAY also appear in `headers` so per-account tokens override the host's default secret.
        const NEVER: [&str; 12] = [
            "authorization",
            "proxy-authorization",
            "cookie",
            "host",
            "content-type",
            "content-length",
            "content-encoding",
            "transfer-encoding",
            "connection",
            "idempotency-key",
            "user-agent",
            "expect",
        ];
        h.headers.retain(|name| {
            let token = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            let ok = token && !NEVER.contains(&name.as_str());
            if !ok {
                let msg = if name.chars().any(|c| c.is_ascii_uppercase()) {
                    format!("http entry `{}`: header `{name}` is not allowed: header names must be lower case (e.g. `{}`)", h.host, name.to_ascii_lowercase())
                } else {
                    format!("http entry `{}`: a body cannot be allowed to set the header `{name}`", h.host)
                };
                d.fix(
                    "E041",
                    file,
                    msg,
                    "headers lists names in lower case that the body may set with cx.http.header(name, value), such as headers = [\"x-request-id\", \"stripe-version\"]. Not among them: authorization, cookie (use `secret`, `bearer = true`, or `raw_authorization = true`), and content-type, content-length, host, idempotency-key and the like, which the request decides itself",
                );
            }
            ok
        });
        out.push(h);
    }
    out
}

const WEBHOOK_FORMS: &str = "write [webhook] with secret = \"HOOK_SECRET\" (the name of an environment variable) and scheme = \"stripe\", or scheme = \"hmac-sha256\" with header = \"x-signature\" (the header that carries HMAC-SHA-256 of the body) and optionally encoding = \"hex\" or \"base64\", prefix = \"sha256=\", timestamp = \"x-timestamp\" (a header of Unix seconds: then \"<timestamp>.<body>\" is signed) and tolerance = 300 (seconds); or scheme = \"hmac-kv\" with header = \"x-signature\" (and optional prefix = \"v1=\" / \"h1=\" and tolerance = 300) for a single comma-separated t=<seconds>,<key>=<hex> HMAC-SHA-256 header over \"<t>.<body>\"; or scheme = \"token\" with header = \"x-webhook-token\" (and optional prefix = \"Bearer \") for a constant-time shared-token header check; or scheme = \"tiktok\" (the TikTok-Signature header, t=<seconds>,s=<hex>, with the app's client secret); or scheme = \"svix\" (Standard Webhooks / Clerk); or scheme = \"none\" (unsigned JSON webhook with cx.payload, e.g. authenticated by a secret URL token or payload secret)";

/// `[webhook]`: how the requests a script is sent are signed. Only an action anyone may call
/// can have one: the signature is the caller's proof, and it is all the proof there is.
pub fn webhook(t: &Table, action: bool, public: bool, file: &str, d: &mut Diags) -> Option<WebhookSpec> {
    let w = match t.get("webhook")? {
        Value::Table(w) => w,
        _ => {
            d.fix("E044", file, "`webhook` must be a table", WEBHOOK_FORMS);
            return None;
        }
    };
    let before = d.list.len();
    if !action {
        d.fix(
            "E044",
            file,
            "only an action can take signed webhooks: a sender posts them, and a page is a GET and a job has no caller",
            "make this script kind = \"action\" with a POST route, or remove [webhook]",
        );
    } else if !public {
        d.fix(
            "E044",
            file,
            "a script with [webhook] must be actor = \"public\": its caller is another server, which has no session, and the signature is its proof",
            "write actor = \"public\"; the server refuses every request that is not rightly signed before the script runs",
        );
    }
    for k in w.keys().filter(|k| !["secret", "scheme", "header", "encoding", "prefix", "timestamp", "tolerance", "optional"].contains(&k.as_str())) {
        d.fix("E044", file, format!("unknown key `{k}` in [webhook]"), WEBHOOK_FORMS);
    }
    let text = |k: &str, d: &mut Diags| match w.get(k) {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            d.fix("E044", file, format!("`{k}` in [webhook] must be text"), WEBHOOK_FORMS);
            None
        }
    };
    let scheme = text("scheme", d).unwrap_or_default();
    let secret = text("secret", d).unwrap_or_default();
    if scheme != "none" {
        let name_ok = !secret.is_empty()
            && secret.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && !secret.starts_with(|c: char| c.is_ascii_digit());
        if !name_ok || secret.starts_with("KUMI_") {
            d.fix(
                "E044",
                file,
                format!("[webhook]: `{secret}` cannot name a secret"),
                "secret is the name of an environment variable, in capitals, digits and underscores, not starting with KUMI_: secret = \"STRIPE_WEBHOOK_SECRET\". The server reads it at start; the value never appears in a spec",
            );
        }
    }
    let header_ok = |name: &str| !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    let mut out = WebhookSpec {
        secret,
        scheme: match scheme.as_str() {
            // Timestamped key-value HMAC headers (`t=<seconds>,<key>=<hex>` over `<t>.<body>`):
            // Stripe (`v1=`), general `hmac-kv` (any header & key), and TikTok (`s=`).
            "stripe" | "hmac-kv" | "tiktok" => WebhookScheme::Stripe,
            "svix" => WebhookScheme::Svix,
            "token" => WebhookScheme::Token,
            "none" => WebhookScheme::None,
            _ => WebhookScheme::Hmac,
        },
        header: String::new(),
        base64: false,
        prefix: String::new(),
        timestamp: None,
        tolerance: 0,
        optional: match w.get("optional") {
            None => false,
            Some(Value::Boolean(b)) => *b,
            Some(_) => {
                d.fix("E044", file, "[webhook]: `optional` must be true or false", WEBHOOK_FORMS);
                false
            }
        },
    };
    match scheme.as_str() {
        "stripe" => {
            for k in ["header", "encoding", "prefix", "timestamp"] {
                if w.contains_key(k) {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: scheme \"stripe\" takes no `{k}`"),
                        "remove it: the stripe scheme reads the Stripe-Signature header (t=<seconds>,v1=<hex>) and nothing else; only `tolerance` can be set",
                    );
                }
            }
            out.header = kumi_rt::webhook::STRIPE_HEADER.to_string();
            out.tolerance = kumi_rt::webhook::DEFAULT_TOLERANCE;
        }
        "hmac-kv" => {
            for k in ["encoding", "timestamp"] {
                if w.contains_key(k) {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: scheme \"hmac-kv\" takes no `{k}`"),
                        "remove it: hmac-kv reads one comma-separated header `t=<seconds>,<key>=<hex>` whose time is signed with the body; set `header`, and optionally `prefix` (default \"v1=\") and `tolerance` (default 300)",
                    );
                }
            }
            out.header = text("header", d).unwrap_or_default();
            if !header_ok(&out.header) {
                d.fix(
                    "E044",
                    file,
                    format!("[webhook]: `{}` cannot name the signature's header", out.header),
                    "header is the lower-case name of the header carrying `t=<seconds>,<key>=<hex>`, e.g. header = \"x-webhook-signature\"",
                );
            }
            if let Some(pfx) = text("prefix", d) {
                let valid = pfx.len() <= 32
                    && pfx
                        .strip_suffix('=')
                        .is_some_and(|name| !name.is_empty() && name != "t" && name.chars().all(|c| c.is_ascii_graphic() && c != ',' && c != '='));
                if !valid {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: `{pfx}` cannot be an hmac-kv prefix"),
                        "prefix is the signature key with its `=` (such as \"v1=\", \"h1=\", or \"s=\"): printable ASCII without spaces, commas, or extra `=`, and not \"t=\"",
                    );
                } else if pfx != "v1=" {
                    out.prefix = pfx;
                }
            }
            out.tolerance = kumi_rt::webhook::DEFAULT_TOLERANCE;
        }
        "tiktok" => {
            for k in ["encoding", "prefix", "timestamp"] {
                if w.contains_key(k) {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: scheme \"tiktok\" takes no `{k}`"),
                        "remove it: the tiktok scheme reads one header, TikTok-Signature (t=<seconds>,s=<hex>), whose time is signed with the body; only `header` (when a proxy renames it) and `tolerance` can be set",
                    );
                }
            }
            out.header = text("header", d).unwrap_or_else(|| kumi_rt::webhook::TIKTOK_HEADER.to_string());
            if !header_ok(&out.header) {
                d.fix(
                    "E044",
                    file,
                    format!("[webhook]: `{}` cannot name the signature's header", out.header),
                    "leave header out for TikTok's own (tiktok-signature), or name the header in lower case: header = \"tiktok-signature\"",
                );
            }
            out.prefix = kumi_rt::webhook::TIKTOK_PREFIX.to_string();
            out.tolerance = kumi_rt::webhook::DEFAULT_TOLERANCE;
        }
        "svix" => {
            for k in ["header", "encoding", "prefix", "timestamp"] {
                if w.contains_key(k) {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: scheme \"svix\" takes no `{k}`"),
                        "remove it: the svix scheme reads svix-id, svix-timestamp and svix-signature (v1,<base64>) and nothing else; only `tolerance` can be set",
                    );
                }
            }
            out.header = kumi_rt::webhook::SVIX_HEADER.to_string();
            out.base64 = true;
            out.timestamp = Some(kumi_rt::webhook::SVIX_TIMESTAMP_HEADER.to_string());
            out.tolerance = kumi_rt::webhook::DEFAULT_TOLERANCE;
        }
        "hmac-sha256" => {
            out.header = text("header", d).unwrap_or_default();
            if !header_ok(&out.header) {
                d.fix(
                    "E044",
                    file,
                    format!("[webhook]: `{}` cannot name the signature's header", out.header),
                    "header is the name of the header that carries the signature, in lower case: header = \"x-hub-signature-256\"",
                );
            }
            match text("encoding", d).as_deref() {
                None | Some("hex") => {}
                Some("base64") => out.base64 = true,
                Some(other) => d.fix("E044", file, format!("[webhook]: unknown encoding `{other}`"), "encoding is \"hex\" (the default) or \"base64\""),
            }
            out.prefix = text("prefix", d).unwrap_or_default();
            if out.prefix.len() > 32 || !out.prefix.chars().all(|c| c.is_ascii_graphic() && c != ',') {
                d.fix("E044", file, format!("[webhook]: `{}` cannot be a prefix", out.prefix), "prefix is the fixed text in front of the signature in the header, such as \"sha256=\": printable ASCII without spaces or commas, at most 32 characters");
            }
            out.timestamp = text("timestamp", d);
            if let Some(name) = &out.timestamp {
                if !header_ok(name) || *name == out.header {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: `{name}` cannot name the timestamp's header"),
                        "timestamp is the name of another header, in lower case, that carries the time of signing in Unix seconds: timestamp = \"x-timestamp\"",
                    );
                }
                out.tolerance = kumi_rt::webhook::DEFAULT_TOLERANCE;
            }
        }
        "token" => {
            for k in ["encoding", "timestamp", "tolerance"] {
                if w.contains_key(k) {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: scheme \"token\" takes no `{k}`"),
                        "remove it: scheme = \"token\" compares one header in constant time against `secret` (with optional `prefix`)",
                    );
                }
            }
            out.header = text("header", d).unwrap_or_default();
            if !header_ok(&out.header) {
                d.fix(
                    "E044",
                    file,
                    format!("[webhook]: `{}` cannot name the token's header", out.header),
                    "header is the name of the header that carries the shared token, in lower case: header = \"x-webhook-token\"",
                );
            }
            out.prefix = text("prefix", d).unwrap_or_default();
            if out.prefix.len() > 32 || out.prefix.starts_with(' ') || !out.prefix.chars().all(|c| (c.is_ascii_graphic() || c == ' ') && c != ',') {
                d.fix(
                    "E044",
                    file,
                    format!("[webhook]: `{}` cannot be a prefix", out.prefix),
                    "prefix is the fixed text in front of the token in the header, such as \"Bearer \": printable ASCII without leading spaces or commas, at most 32 characters",
                );
            }
        }
        "none" => {
            for k in ["secret", "header", "encoding", "prefix", "timestamp", "tolerance"] {
                if w.contains_key(k) {
                    d.fix(
                        "E044",
                        file,
                        format!("[webhook]: scheme \"none\" takes no `{k}`"),
                        "remove it: scheme = \"none\" accepts unsigned JSON webhooks (exposed via cx.payload) without checking a signature header",
                    );
                }
            }
        }
        "" => d.fix("E044", file, "[webhook] has no scheme", WEBHOOK_FORMS),
        other => d.fix(
            "E044",
            file,
            format!("[webhook]: unknown scheme `{other}`"),
            "scheme is \"stripe\", \"hmac-kv\", \"tiktok\", \"svix\", \"hmac-sha256\", \"token\" or \"none\"",
        ),
    }
    let has_time = matches!(out.scheme, WebhookScheme::Stripe | WebhookScheme::Svix) || out.timestamp.is_some();
    if !matches!(scheme.as_str(), "token" | "none") {
        match w.get("tolerance") {
            None => {}
            Some(Value::Integer(n)) if (1..=kumi_rt::webhook::MAX_TOLERANCE).contains(n) && has_time => out.tolerance = *n,
            Some(Value::Integer(_)) if !has_time => d.fix(
                "E044",
                file,
                "[webhook]: `tolerance` needs a time that is signed, and this webhook names none",
                "name the header that carries the time of signing (timestamp = \"x-timestamp\"), or remove tolerance",
            ),
            Some(_) => d.fix(
                "E044",
                file,
                "[webhook]: `tolerance` must be a number of seconds from 1 to 86400",
                "for example tolerance = 300, which is also what is used when it is left out",
            ),
        }
    }
    (d.list.len() == before).then_some(out)
}

/// `http` in an `[[example]]`: the answers its waited-for requests get, in order.
pub fn example_answers(example: &Table, ctx: &str, declared: bool, file: &str, d: &mut Diags) -> Vec<ExampleHttpAnswer> {
    let fix = "for example: http = [{ status = 200, body = \"{\\\"id\\\":\\\"ch_1\\\"}\", headers = { etag = \"\\\"v1\\\"\" } }, { status = 0 }]: one answer per request the script waits for, in order; status 0 means no answer came; headers is optional";
    if !declared {
        if let Some(k) = ["http", "http_sent", "http_contains", "http_lacks"].into_iter().find(|k| example.contains_key(*k)) {
            d.fix(
                "E013",
                file,
                format!("{ctx}: `{k}` is for a script that declares http under [effects], and this one does not"),
                "add http = [\"<host>\"] under [effects], or remove the key",
            );
        }
        return Vec::new();
    }
    let mut out = Vec::new();
    match example.get("http") {
        None => {}
        Some(Value::Array(list)) => {
            for item in list {
                match example_answer_of(item) {
                    Some(a) => out.push(a),
                    None => d.fix("E013", file, format!("{ctx}: cannot read an answer in `http`"), fix),
                }
            }
        }
        Some(_) => d.fix("E013", file, format!("{ctx}: `http` must be a list of answers"), fix),
    }
    out
}

const WAITED: &[&str] = &["get", "post_json", "post_form", "put_json", "patch_json", "delete", "get_file", "post_file", "put_file"];
const LATER: &[&str] = &["post_json_later"];

/// The methods of `cx.password` that take a password as their first argument.
const TAKES_A_PASSWORD: &[&str] = &["hash", "verify", "verify_absent"];
/// Methods that hand on the value they are called on, changed at most in its form: an
/// expression made of an input and these is still that input.
const PASSES_ON: &[&str] = &["as_str", "as_ref", "as_deref", "clone", "to_string", "to_owned", "trim", "borrow"];

/// The input a run of tokens is, when it is nothing but an input: `&input.password`,
/// `input.password.as_str()`, `input.new.clone()`. `None` for anything more: a call, a
/// macro, a value put together from several.
fn input_of<'a>(t: &[super::body::Tok<'a>]) -> Option<&'a str> {
    let mut i = 0;
    while t.get(i).is_some_and(|x| x.kind == Kind::Punct && matches!(x.s, "&" | "*") || x.s == "mut") {
        i += 1;
    }
    let is = |i: usize, s: &str| t.get(i).is_some_and(|x| x.s == s && x.kind != Kind::Lit);
    if !(is(i, "input") && is(i + 1, ".") && t.get(i + 2).is_some_and(|x| x.kind == Kind::Ident)) {
        return None;
    }
    let name = t[i + 2].s;
    i += 3;
    while i < t.len() {
        if is(i, "?") {
            i += 1;
        } else if is(i, ".") && t.get(i + 1).is_some_and(|x| PASSES_ON.contains(&x.s)) && is(i + 2, "(") && is(i + 3, ")") {
            i += 4;
        } else {
            return None;
        }
    }
    Some(name)
}

/// The inputs a body hands to `cx.password.hash`, `.verify` or `.verify_absent` as the
/// password, each with the method it is handed to. Only what can be followed with
/// certainty is named: the input itself (`&input.password`), or a name bound to nothing but
/// the input (`let p = &input.password;`, `if let Some(p) = &input.password`). Anything
/// else (a value a function returned, text put together) is passed over: no guess.
pub fn password_inputs(src: &str) -> Vec<(String, &'static str)> {
    let Ok(t) = lex(src) else { return Vec::new() };
    let is = |i: usize, s: &str| t.get(i).is_some_and(|x| x.s == s && x.kind != Kind::Lit);
    // The names bound to an input and nothing else: `let [mut] p = <input>;`, and `Some(p)`
    // in a `let` whose other side is an input.
    let mut bound: Vec<(&str, &str)> = Vec::new();
    let mut twice: Vec<&str> = Vec::new();
    for i in 0..t.len() {
        if !is(i, "let") {
            continue;
        }
        let Some(eq) = (i + 1..t.len().min(i + 8)).find(|k| is(*k, "=")) else { continue };
        let pattern: Vec<&str> = t[i + 1..eq].iter().map(|x| x.s).filter(|s| *s != "mut" && *s != "ref").collect();
        let name = match pattern.as_slice() {
            [name] => *name,
            ["Some", "(", name, ")"] => *name,
            _ => continue,
        };
        let end = (eq + 1..t.len()).find(|k| is(*k, ";") || is(*k, "{") || is(*k, "else")).unwrap_or(t.len());
        match input_of(&t[eq + 1..end]) {
            Some(input) if !bound.iter().any(|(n, _)| *n == name) => bound.push((name, input)),
            // A name bound more than once, or once to something else, is not followed.
            _ => twice.push(name),
        }
    }
    bound.retain(|(n, _)| !twice.contains(n));
    let mut out: Vec<(String, &'static str)> = Vec::new();
    for i in 0..t.len() {
        if !(is(i, "cx") && is(i + 1, ".") && is(i + 2, "password") && is(i + 3, ".") && is(i + 5, "(")) {
            continue;
        }
        let Some(method) = TAKES_A_PASSWORD.iter().find(|m| is(i + 4, m)) else { continue };
        // The first argument: up to the comma or the bracket that closes the call.
        let mut depth = 0usize;
        let Some(end) = (i + 6..t.len()).find(|k| {
            match t[*k].s {
                "(" | "[" | "{" if t[*k].kind == Kind::Punct => depth += 1,
                ")" | "]" | "}" if t[*k].kind == Kind::Punct && depth > 0 => depth -= 1,
                ")" | "," if t[*k].kind == Kind::Punct => return true,
                _ => {}
            }
            false
        }) else {
            continue;
        };
        let arg = &t[i + 6..end];
        let through_name = || {
            let rest: Vec<_> = arg.iter().filter(|x| !(x.kind == Kind::Punct && matches!(x.s, "&" | "*"))).collect();
            match rest.as_slice() {
                [name] if name.kind == Kind::Ident => bound.iter().find(|(n, _)| *n == name.s).map(|(_, input)| *input),
                _ => None,
            }
        };
        if let Some(input) = input_of(arg).or_else(through_name)
            && !out.iter().any(|(have, _)| have == input)
        {
            out.push((input.to_string(), method));
        }
    }
    out
}

/// Look at a body's calls to `cx.http`. Where the address is written out (a string, or the
/// start of a `format!`), its host must be one the script declares: error `E042`. Returns
/// whether the body stores requests for sending after the commit.
pub fn body_requests(src: &str, file: &str, hosts: &[HttpHost], write_queries: &[&str], d: &mut Diags) -> bool {
    let Ok(t) = lex(src) else { return false };
    let is = |i: usize, s: &str| t.get(i).is_some_and(|x| x.s == s && x.kind != Kind::Lit);
    let mut later = false;
    // Track unconditional top-level `cx.db.<write_q>(` inside `fn run` so a subsequent waited
    // `cx.http.<WAITED>(...)` is caught at `kumi check` time instead of failing only at runtime.
    let mut in_run = false;
    let mut brace_depth: usize = 0;
    let mut wrote_in_run = false;
    let mut warned_after_write = false;
    for i in 0..t.len() {
        if !in_run && is(i, "fn") && is(i + 1, "run") {
            if let Some(open) = (i + 2..t.len()).find(|&k| is(k, "{")) {
                // We will enter `run` when `i` reaches `open`.
                let _ = open;
            }
            in_run = true;
            brace_depth = 0;
            wrote_in_run = false;
        }
        if in_run {
            if is(i, "{") {
                brace_depth += 1;
            } else if is(i, "}") {
                brace_depth = brace_depth.saturating_sub(1);
                if brace_depth == 0 {
                    in_run = false;
                }
            } else if brace_depth == 1
                && !write_queries.is_empty()
                && is(i, "db")
                && is(i + 1, ".")
                && is(i + 3, "(")
                && t.get(i + 2).is_some_and(|m| write_queries.contains(&m.s))
            {
                wrote_in_run = true;
            }
        }
        if !(is(i, "http") && is(i + 1, ".") && is(i + 3, "(")) {
            continue;
        }
        // `cx.http.header(..).header(..).post_json(..)`: the request is the call after the headers.
        let mut i = i;
        let mut used_bearer = false;
        let mut used_raw_auth = false;
        while is(i + 2, "header") || is(i + 2, "bearer") || is(i + 2, "authorization") || is(i + 2, "key") {
            if is(i + 2, "bearer") {
                used_bearer = true;
            } else if is(i + 2, "authorization") {
                used_raw_auth = true;
            }
            let mut depth = 0usize;
            let Some(close) = (i + 3..t.len()).find(|k| {
                if is(*k, "(") {
                    depth += 1;
                } else if is(*k, ")") {
                    depth -= 1;
                }
                depth == 0
            }) else {
                break;
            };
            if !(is(close + 1, ".") && is(close + 3, "(")) {
                break;
            }
            // The closing bracket stands where `http` stood: a dot and a method follow it.
            i = close;
        }
        let Some(method) = t.get(i + 2).map(|x| x.s) else { continue };
        if LATER.contains(&method) {
            later = true;
            if used_bearer {
                let line = t.get(i + 2).map_or(1, |x| x.line);
                d.fix(
                    "E042",
                    &format!("{file}:{line}"),
                    format!("cx.http.bearer(..).{method}(..): a per-call bearer token cannot be queued for later"),
                    "per-account tokens are never stored in the kumi_http queue; call `cx.http.bearer(&token).post_json(...)` inside a job instead",
                );
            }
            if used_raw_auth {
                let line = t.get(i + 2).map_or(1, |x| x.line);
                d.fix(
                    "E042",
                    &format!("{file}:{line}"),
                    format!("cx.http.authorization(..).{method}(..): a per-call Authorization header cannot be queued for later"),
                    "per-account credentials are never stored in the kumi_http queue; call `cx.http.authorization(&val).post_json(...)` inside a job instead",
                );
            }
        } else if !WAITED.contains(&method) {
            continue;
        } else if in_run && wrote_in_run && !warned_after_write {
            warned_after_write = true;
            let line = t.get(i + 2).map_or(1, |x| x.line);
            d.fix(
                "E042",
                &format!("{file}:{line}"),
                format!("cx.http.{method}(..) runs after a database write in `run`"),
                "waited HTTP calls cannot run while a write transaction is open: move the waited call before the first cx.db write, or use `cx.http.post_json_later(...)` / a job",
            );
        }
        if hosts.is_empty() {
            // Not declared at all: the compiler says so (`no field http`).
            continue;
        }
        // The first argument: "…", &"…", format!("…", ..) or &format!("…", ..).
        let mut k = i + 4;
        if is(k, "&") {
            k += 1;
        }
        let formatted = is(k, "format") && is(k + 1, "!") && is(k + 2, "(");
        if formatted {
            k += 3;
        }
        let Some(lit) = t.get(k).filter(|x| x.kind == Kind::Lit && x.s.starts_with('"') && x.s.len() >= 2) else { continue };
        let text = &lit.s[1..lit.s.len() - 1];
        if text.contains('\\') {
            continue;
        }
        // In a format string the address is known up to its first placeholder.
        let known = if formatted { text.split('{').next().unwrap_or("") } else { text };
        let whole = known.len() == text.len();
        let at = format!("{file}:{}", lit.line);
        let declared: Vec<&str> = hosts.iter().map(|h| h.host.as_str()).collect();
        let rest = match (known.strip_prefix("https://"), known.strip_prefix("http://")) {
            (Some(r), _) | (_, Some(r)) => r,
            _ if whole || known.len() >= 8 => {
                d.fix("E042", &at, format!("cx.http.{method}: `{known}` is not an address a script may use"), kumi_rt::outbound::ADDRESS_RULE);
                continue;
            }
            _ => continue,
        };
        // The host is certain only when the known part goes past it.
        let Some(end) = rest.find(['/', '?', '#']).or(whole.then_some(rest.len())) else { continue };
        let slice = &known[..known.len() - rest.len() + end];
        let parsed_host = match kumi_rt::outbound::host_of(slice) {
            Ok(h) => Ok(h),
            Err(e) => match kumi_rt::outbound::host_of_allowing_http(slice) {
                Ok(h) if hosts.iter().any(|decl| decl.allow_private && decl.host.eq_ignore_ascii_case(&h)) => Ok(h),
                _ => Err(e),
            },
        };
        match parsed_host {
            Ok(host)
                if declared.contains(&host.as_str())
                    || declared.contains(&kumi_rt::outbound::ANY_HOST)
                    || (slice.starts_with("https://")
                        && !kumi_rt::outbound::inside(&host)
                        && declared.iter().any(|h| h.starts_with(kumi_rt::outbound::HOST_LIST_PREFIX))) =>
            {
                if LATER.contains(&method) && hosts.iter().any(|decl| decl.host.eq_ignore_ascii_case(&host) && !decl.json_secrets.is_empty()) {
                    d.fix(
                        "E042",
                        &at,
                        format!("cx.http.{method}(..) targets `{host}`, which declares `json_secrets`"),
                        "secrets injected with `json_secrets` cannot be stored in the kumi_http queue; call `cx.http.post_json`/`put_json`/`patch_json` directly (or inside a job) instead",
                    );
                }
            }
            Ok(host) => d.fix(
                "E042",
                &at,
                format!("cx.http.{method} sends to `{host}`, which effects.http does not declare"),
                format!("add \"{host}\" to http under [effects] in spec.toml (declared now: {})", declared.join(", ")),
            ),
            Err(_) => d.fix("E042", &at, format!("cx.http.{method}: `{known}` is not an address a script may use"), kumi_rt::outbound::ADDRESS_RULE),
        }
    }
    later
}

#[cfg(test)]
mod password_tests {
    use super::password_inputs;

    fn named(body: &str) -> Vec<(String, &'static str)> {
        password_inputs(&format!("pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n{body}\n}}\n"))
    }

    #[test]
    fn an_input_handed_to_the_password_capability_is_named_and_nothing_is_guessed() {
        let one = |input: &str, method: &'static str| vec![(input.to_string(), method)];
        // The input itself, in the forms a body writes it.
        assert_eq!(named("let h = cx.password.hash(&input.password);"), one("password", "hash"));
        assert_eq!(named("if !cx.password.verify(input.current.as_str(), &stored) { return Err(Error::Wrong); }"), one("current", "verify"));
        assert_eq!(named("let _ = cx.password.verify_absent(&input.pw.clone());"), one("pw", "verify_absent"));
        // A name bound to nothing but the input.
        assert_eq!(named("let p = &input.password;\nlet h = cx.password.hash(p);"), one("password", "hash"));
        assert_eq!(named("let mut p = input.password.trim().to_string();\ncx.password.hash(&p);"), one("password", "hash"));
        assert_eq!(named("if let Some(p) = &input.new { let h = cx.password.hash(p); }"), one("new", "hash"));
        assert_eq!(named("let Some(p) = input.new.as_deref() else { return Err(Error::No) };\ncx.password.hash(p);"), one("new", "hash"));
        // Each input once, with the first method it is handed to.
        assert_eq!(
            named("let a = cx.password.hash(&input.new);\nlet b = cx.password.verify(&input.current, &s);\nlet c = cx.password.hash(&input.new);"),
            vec![("new".to_string(), "hash"), ("current".to_string(), "verify")]
        );
        // Not followed, so not named: a value something returned, text put together, a name
        // bound twice, the second argument, another capability, a comment and a string.
        for quiet in [
            "let p = pepper(&input.password);\ncx.password.hash(&p);",
            "cx.password.hash(&format!(\"{}{}\", input.password, input.email));",
            "let mut p = &input.a;\nlet p = &input.b;\ncx.password.hash(p);",
            "let p = if input.flag { &input.a } else { &input.b };\ncx.password.hash(p);",
            "cx.password.verify(&stored, &input.hash);",
            "cx.mail.send(&input.password, \"s\", \"t\");",
            "// cx.password.hash(&input.password)\nlet s = \"cx.password.hash(&input.password)\";",
            "cx.password.hash(&row.password);",
        ] {
            assert_eq!(named(quiet), Vec::new(), "{quiet}");
        }
    }
}

#[cfg(test)]
mod webhook_tests {
    use super::{WebhookScheme, WebhookSpec, webhook};
    use crate::diag::Diags;
    use toml::Table;

    fn hook(toml_text: &str) -> (Option<WebhookSpec>, Vec<String>) {
        let t: Table = toml_text.parse().expect("toml");
        let mut d = Diags::default();
        let got = webhook(&t, true, true, "scripts/tiktok/webhook/spec.toml", &mut d);
        (got, d.list.iter().map(|x| format!("{} {} | {}", x.code, x.msg, x.fix.as_deref().unwrap_or(""))).collect())
    }

    #[test]
    fn a_tiktok_webhook_reads_its_one_header_with_s_signatures() {
        let (got, diags) = hook("[webhook]\nscheme = \"tiktok\"\nsecret = \"TIKTOK_CLIENT_SECRET\"\n");
        assert_eq!(diags, Vec::<String>::new());
        let w = got.expect("a tiktok webhook");
        assert_eq!(
            (w.scheme, w.header.as_str(), w.prefix.as_str(), w.base64, w.timestamp.as_deref(), w.tolerance),
            (WebhookScheme::Stripe, "tiktok-signature", "s=", false, None, 300)
        );
        assert!(
            w.rust("tiktok/webhook").contains(
                "scheme: ::kumi_rt::webhook::Scheme::Stripe, header: \"tiktok-signature\", encoding: ::kumi_rt::webhook::Encoding::Hex, prefix: \"s=\""
            )
        );
        // A header a proxy renamed, and a tolerance of the app's own.
        let (got, diags) = hook("[webhook]\nscheme = \"tiktok\"\nsecret = \"TT_SECRET\"\nheader = \"x-tiktok-signature\"\ntolerance = 60\n");
        assert_eq!(diags, Vec::<String>::new());
        let w = got.expect("a renamed header");
        assert_eq!((w.header.as_str(), w.tolerance), ("x-tiktok-signature", 60));
        // What the scheme fixes cannot be set, and a header must be a header's name.
        for (extra, wanted) in [
            ("prefix = \"v1=\"", "takes no `prefix`"),
            ("encoding = \"base64\"", "takes no `encoding`"),
            ("timestamp = \"x-timestamp\"", "takes no `timestamp`"),
            ("header = \"TikTok-Signature\"", "cannot name the signature's header"),
            ("tolerance = 0", "`tolerance` must be a number of seconds"),
        ] {
            let (got, diags) = hook(&format!("[webhook]\nscheme = \"tiktok\"\nsecret = \"TT_SECRET\"\n{extra}\n"));
            assert!(got.is_none() && diags.iter().any(|m| m.starts_with("E044") && m.contains(wanted)), "{extra}: {diags:?}");
        }
        // The list of schemes in the fix line names it.
        let (_, diags) = hook("[webhook]\nscheme = \"tik-tok\"\nsecret = \"TT_SECRET\"\n");
        assert_eq!(
            diags,
            vec![
                "E044 [webhook]: unknown scheme `tik-tok` | scheme is \"stripe\", \"hmac-kv\", \"tiktok\", \"svix\", \"hmac-sha256\", \"token\" or \"none\""
                    .to_string()
            ]
        );
    }

    #[test]
    fn an_hmac_kv_webhook_reads_any_header_and_optional_signature_prefix() {
        // Default prefix (`v1=`) with custom header.
        let (got, diags) = hook("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-provider-signature\"\n");
        assert_eq!(diags, Vec::<String>::new());
        let w = got.expect("an hmac-kv webhook");
        assert_eq!(
            (w.scheme, w.header.as_str(), w.prefix.as_str(), w.base64, w.timestamp.as_deref(), w.tolerance),
            (WebhookScheme::Stripe, "x-provider-signature", "", false, None, 300)
        );
        assert!(w.rust("hooks/provider").contains(
            "scheme: ::kumi_rt::webhook::Scheme::Stripe, header: \"x-provider-signature\", encoding: ::kumi_rt::webhook::Encoding::Hex, prefix: \"\""
        ));

        // Explicit `v1=` normalizes to default `""`, while custom key (`h1=`) and tolerance are preserved.
        let (got, diags) = hook("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-provider-signature\"\nprefix = \"v1=\"\n");
        assert_eq!(diags, Vec::<String>::new());
        assert_eq!(got.unwrap().prefix, "");

        let (got, diags) =
            hook("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-billing-signature\"\nprefix = \"h1=\"\ntolerance = 120\n");
        assert_eq!(diags, Vec::<String>::new());
        let w = got.expect("custom prefix hmac-kv");
        assert_eq!((w.header.as_str(), w.prefix.as_str(), w.tolerance), ("x-billing-signature", "h1=", 120));

        // Validation rejects missing/uppercase header, invalid prefix, or unsupported keys.
        for (body, wanted) in [
            ("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\n", "cannot name the signature's header"),
            ("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"X-Sig\"\n", "cannot name the signature's header"),
            ("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-sig\"\nprefix = \"v1\"\n", "cannot be an hmac-kv prefix"),
            ("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-sig\"\nprefix = \"t=\"\n", "cannot be an hmac-kv prefix"),
            ("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-sig\"\nencoding = \"base64\"\n", "takes no `encoding`"),
            ("[webhook]\nscheme = \"hmac-kv\"\nsecret = \"HOOK_SECRET\"\nheader = \"x-sig\"\ntimestamp = \"x-ts\"\n", "takes no `timestamp`"),
        ] {
            let (got, diags) = hook(body);
            assert!(got.is_none() && diags.iter().any(|m| m.starts_with("E044") && m.contains(wanted)), "{body}: {diags:?}");
        }

        // End-to-end runtime check with custom header & custom `h1=` key (including multi-sig key rotation).
        let rt_hook = kumi_rt::webhook::Webhook {
            script: "hooks/billing",
            secret: "HOOK_SECRET",
            scheme: kumi_rt::webhook::Scheme::Stripe,
            header: "x-billing-signature",
            encoding: kumi_rt::webhook::Encoding::Hex,
            prefix: "h1=",
            timestamp: None,
            tolerance: 120,
        };
        let body = br#"{"event":"asset.ready","id":"a_1"}"#;
        let now_ms = 1_750_000_000_000i64;
        let hdrs = kumi_rt::webhook::test_headers(&rt_hook, body, now_ms, true);
        assert_eq!(hdrs[0].0, "x-billing-signature");
        assert!(hdrs[0].1.contains(",h1="), "{}", hdrs[0].1);
        assert!(kumi_rt::webhook::check(&rt_hook, kumi_rt::webhook::TEST_SECRET, &hdrs, body, now_ms).is_ok());
        // Multiple h1= entries during key rotation: second entry matches.
        let rotated = vec![("x-billing-signature".to_string(), format!("t=1750000000,h1={},{}", "0".repeat(64), hdrs[0].1.split_once(',').unwrap().1))];
        assert!(kumi_rt::webhook::check(&rt_hook, kumi_rt::webhook::TEST_SECRET, &rotated, body, now_ms).is_ok());
        // Wrong secret / stale timestamp refused.
        let bad = kumi_rt::webhook::test_headers(&rt_hook, body, now_ms, false);
        assert_eq!(kumi_rt::webhook::check(&rt_hook, kumi_rt::webhook::TEST_SECRET, &bad, body, now_ms), Err(kumi_rt::webhook::Refused::Mismatch));
        assert_eq!(kumi_rt::webhook::check(&rt_hook, kumi_rt::webhook::TEST_SECRET, &hdrs, body, now_ms + 121_000), Err(kumi_rt::webhook::Refused::Stale));
    }

    #[test]
    fn a_token_webhook_checks_header_and_optional_prefix() {
        let (got, diags) = hook("[webhook]\nscheme = \"token\"\nsecret = \"HOOK_TOKEN\"\nheader = \"x-webhook-token\"\n");
        assert_eq!(diags, Vec::<String>::new());
        let w = got.expect("a token webhook");
        assert_eq!((w.scheme, w.header.as_str(), w.prefix.as_str(), w.optional), (WebhookScheme::Token, "x-webhook-token", "", false));
        assert!(w.rust("hooks/t").contains("scheme: ::kumi_rt::webhook::Scheme::Token, header: \"x-webhook-token\""));

        let (got, diags) = hook("[webhook]\nscheme = \"token\"\nsecret = \"HOOK_TOKEN\"\nheader = \"authorization\"\nprefix = \"Bearer \"\noptional = true\n");
        assert_eq!(diags, Vec::<String>::new());
        let w = got.expect("a prefixed optional token webhook");
        assert_eq!((w.scheme, w.header.as_str(), w.prefix.as_str(), w.optional), (WebhookScheme::Token, "authorization", "Bearer ", true));

        for (extra, wanted) in [
            ("encoding = \"hex\"", "takes no `encoding`"),
            ("timestamp = \"x-ts\"", "takes no `timestamp`"),
            ("tolerance = 60", "takes no `tolerance`"),
            ("prefix = \" Bearer \"", "cannot be a prefix"),
        ] {
            let (got, diags) = hook(&format!("[webhook]\nscheme = \"token\"\nsecret = \"HOOK_TOKEN\"\nheader = \"x-webhook-token\"\n{extra}\n"));
            assert!(got.is_none() && diags.iter().any(|m| m.starts_with("E044") && m.contains(wanted)), "{extra}: {diags:?}");
        }
        let (got, diags) = hook("[webhook]\nscheme = \"token\"\nsecret = \"HOOK_TOKEN\"\n");
        assert!(got.is_none() && diags.iter().any(|m| m.starts_with("E044") && m.contains("cannot name the token's header")), "{diags:?}");
    }
}
