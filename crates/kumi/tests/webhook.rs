//! Signed webhooks: a script says how the requests it is sent are signed (`[webhook]`), and
//! the server checks each one over the raw body before the body is parsed and before the
//! script runs. Held here: what `kumi check` says about a `[webhook]` that cannot be
//! (`E044`), examples that send a rightly and a wrongly signed request, the script reading
//! the sender's nested JSON (`cx.payload`), and a built app over HTTP: right signatures in
//! both schemes (one of them made by another implementation), and every way of being wrong.
use crate::capkit;
use capkit::*;
use kumi_rt::webhook::{Encoding, Scheme, Webhook, sign};
use std::path::Path;
use std::process::Command;

const SCHEMA: &str = "CREATE TABLE events (id INTEGER PRIMARY KEY, event_id TEXT NOT NULL UNIQUE, kind TEXT NOT NULL, customer TEXT NOT NULL);\n";

const STRIPE: &str = "[webhook]\nsecret = \"STRIPE_WEBHOOK_SECRET\"\nscheme = \"stripe\"\n";
const GENERIC: &str = "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"hmac-sha256\"\nheader = \"x-signature\"\nencoding = \"base64\"\nprefix = \"v1=\"\ntimestamp = \"x-timestamp\"\ntolerance = 60\n";

fn spec(route: &str, webhook: &str) -> String {
    format!(
        r#"kind = "action"
route = "POST {route}"
actor = "public"
doc = "Take an event from another server."

{webhook}
[input]
id = {{ type = "text", min = 1, max = 100 }}

[output]
stored = "bool"

[effects]
write = ["events"]

[query.seen]
sql = "SELECT id FROM events WHERE event_id = :event"
args = {{ event = "text" }}
returns = "one?"

[query.store]
sql = "INSERT INTO events (event_id, kind, customer) VALUES (:event, :kind, :customer)"
args = {{ event = "text", kind = "text", customer = "text" }}
returns = "id"

[[example]]
name = "stores a signed event, read from the sender's nested body"
payload = '{{"id": "evt_1", "type": "invoice.paid", "data": {{"object": {{"customer": "cus_9"}}}}}}'
ok = {{ stored = true }}
db = [{{ sql = "SELECT kind || ' ' || customer FROM events WHERE event_id = 'evt_1'", is = "invoice.paid cus_9" }}]

[[example]]
name = "the same event again is not stored twice"
seed = "INSERT INTO events (event_id, kind, customer) VALUES ('evt_1', 'invoice.paid', 'cus_9')"
payload = '{{"id": "evt_1", "type": "invoice.paid"}}'
ok = {{ stored = false }}

[[example]]
name = "a request with a wrong signature never reaches the script"
payload = '{{"id": "evt_2", "type": "invoice.paid"}}'
signed = false
err = "unauthorized"
db = [{{ sql = "SELECT COUNT(*) FROM events", is = 0 }}]

[[example]]
name = "an example with plain input is signed too"
input = {{ id = "evt_3" }}
ok = {{ stored = true }}
db = [{{ sql = "SELECT kind FROM events WHERE event_id = 'evt_3'", is = "unknown" }}]
"#
    )
}

const BODY: &str = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.seen(&input.id)?.is_some() {
        return Ok(Output { stored: false });
    }
    let kind = cx.payload.text("type").unwrap_or_else(|| "unknown".to_string());
    let customer: String = cx.payload.text("data.object.customer").unwrap_or_default();
    cx.db.store(&input.id, &kind, &customer)?;
    Ok(Output { stored: true })
}
"#;

fn hooks(name: &str, stripe_spec: &str) -> std::path::PathBuf {
    let generic = spec("/hooks/generic", GENERIC);
    app(
        name,
        &[
            ("schema.sql", SCHEMA),
            ("scripts/hooks/stripe/spec.toml", stripe_spec),
            ("scripts/hooks/stripe/body.rs", BODY),
            ("scripts/hooks/generic/spec.toml", &generic),
            ("scripts/hooks/generic/body.rs", BODY),
        ],
    )
}

fn remove(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn examples_send_rightly_and_wrongly_signed_requests() {
    let dir = hooks("hook-examples", &spec("/hooks/stripe", STRIPE));
    let (ok, out) = kumi(&dir, &["test"]);
    // Four examples and the property test, per script.
    assert!(ok && out.contains("10 tests passed"), "{out}");
    // What the body is told it has.
    let (ok, shown) = kumi(&dir, &["show", "hooks/stripe"]);
    assert!(
        ok && shown.contains("cx.payload.text(path: &str) -> Option<String>")
            && shown.contains("the Stripe-Signature header of the raw body under STRIPE_WEBHOOK_SECRET"),
        "{shown}"
    );
    // The interpreter checks webhook signatures and reads `cx.payload` directly too.
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(ok && quick.contains("in kumi's interpreter"), "{quick}");

    // The signature really is checked in an example: one that claims a wrongly signed request
    // goes through fails, and one whose script would fail on a forged request never gets there.
    let wrong = spec("/hooks/stripe", STRIPE)
        .replace("signed = false\nerr = \"unauthorized\"\ndb = [{ sql = \"SELECT COUNT(*) FROM events\", is = 0 }]", "signed = false\nok = { stored = true }");
    assert_ne!(wrong, spec("/hooks/stripe", STRIPE));
    std::fs::write(dir.join("scripts/hooks/stripe/spec.toml"), wrong).unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E013]") && out.contains("a request with a wrong signature is refused before the script runs"), "{out}");
    assert!(out.contains("fix: write err = \"unauthorized\""), "{out}");
    remove(&dir);
}

#[test]
fn a_webhook_that_cannot_be_is_refused_by_the_check() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "not public",
            "actor = \"user\"",
            &["error[E044] scripts/hooks/stripe/spec.toml: a script with [webhook] must be actor = \"public\"", "fix: write actor = \"public\""],
        ),
        ("no scheme", "[webhook]\nsecret = \"HOOK_SECRET\"\n", &["error[E044]", "[webhook] has no scheme", "scheme = \"stripe\", or scheme = \"hmac-sha256\""]),
        (
            "scheme",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"sha1\"\n",
            &["error[E044]", "unknown scheme `sha1`", "fix: scheme is \"stripe\", \"hmac-kv\", \"tiktok\", \"svix\", \"hmac-sha256\", \"token\" or \"none\""],
        ),
        ("no header", "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"hmac-sha256\"\n", &["error[E044]", "`` cannot name the signature's header"]),
        (
            "header case",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"hmac-sha256\"\nheader = \"X-Signature\"\n",
            &["error[E044]", "`X-Signature` cannot name the signature's header", "in lower case"],
        ),
        (
            "tolerance",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"hmac-sha256\"\nheader = \"x-signature\"\ntolerance = 60\n",
            &["error[E044]", "`tolerance` needs a time that is signed", "timestamp = \"x-timestamp\""],
        ),
        (
            "tolerance range",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"stripe\"\ntolerance = 0\n",
            &["error[E044]", "`tolerance` must be a number of seconds from 1 to 86400"],
        ),
        (
            "secret",
            "[webhook]\nsecret = \"whsec_abc123\"\nscheme = \"stripe\"\n",
            &["error[E044]", "`whsec_abc123` cannot name a secret", "the name of an environment variable"],
        ),
        ("kumi secret", "[webhook]\nsecret = \"KUMI_SECRET\"\nscheme = \"stripe\"\n", &["error[E044]", "`KUMI_SECRET` cannot name a secret"]),
        (
            "stripe header",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"stripe\"\nheader = \"x-signature\"\n",
            &["error[E044]", "scheme \"stripe\" takes no `header`"],
        ),
        (
            "unknown key",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"stripe\"\nalgorithm = \"sha256\"\n",
            &["error[E044]", "unknown key `algorithm` in [webhook]"],
        ),
        (
            "encoding",
            "[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"hmac-sha256\"\nheader = \"x-signature\"\nencoding = \"base32\"\n",
            &["error[E044]", "unknown encoding `base32`"],
        ),
    ];
    for (what, change, says) in cases {
        let text = match change.starts_with("actor") {
            true => spec("/hooks/stripe", STRIPE).replace("actor = \"public\"", change),
            false => spec("/hooks/stripe", change),
        };
        let dir = hooks(&format!("hook-bad-{}", what.replace(' ', "-")), &text);
        let (ok, out) = kumi(&dir, &["check"]);
        remove(&dir);
        assert!(!ok, "{what}: {out}");
        for said in *says {
            assert!(out.contains(said), "{what}: missing `{said}` in:\n{out}");
        }
    }
    // A page cannot take webhooks.
    let page = "kind = \"page\"\nroute = \"GET /hooks/stripe\"\nactor = \"public\"\ntitle = \"x\"\n\n[webhook]\nsecret = \"HOOK_SECRET\"\nscheme = \"stripe\"\n\n[input]\n\n[output]\n\n[effects]\n\n[[example]]\nname = \"renders\"\ninput = {}\nok = {}\n";
    let dir = app(
        "hook-bad-page",
        &[
            ("schema.sql", SCHEMA),
            ("scripts/hooks/stripe/spec.toml", page),
            (
                "scripts/hooks/stripe/body.rs",
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n",
            ),
            ("scripts/hooks/stripe/view.html", "<p>x</p>\n"),
        ],
    );
    let (ok, out) = kumi(&dir, &["check"]);
    remove(&dir);
    assert!(!ok && out.contains("error[E044]") && out.contains("only an action can take signed webhooks"), "{out}");

    // `signed` and `payload` are for scripts with a webhook.
    let dir = hooks("hook-bad-plain", &spec("/hooks/stripe", ""));
    let (ok, out) = kumi(&dir, &["check"]);
    remove(&dir);
    assert!(!ok && out.contains("error[E013]") && out.contains("`signed` is for a script with [webhook], and this one has none"), "{out}");
    assert!(out.contains("`payload` is for a script with [webhook], and this one has none"), "{out}");

    // A payload that is not a JSON object, and a non-path field given in both input and payload.
    let text = spec("/hooks/stripe", STRIPE)
        .replace("payload = '{\"id\": \"evt_2\", \"type\": \"invoice.paid\"}'", "payload = '[1, 2]'")
        .replace("input = { id = \"evt_3\" }", "input = { id = \"evt_3\" }\npayload = '{\"id\": \"evt_3\"}'");
    let dir = hooks("hook-bad-payload", &text);
    let (ok, out) = kumi(&dir, &["check"]);
    remove(&dir);
    assert!(!ok && out.contains("`payload` must be the text of a JSON object") && out.contains("`id` appears in both `input` and `payload`"), "{out}");
}

const STRIPE_HOOK: Webhook = Webhook {
    script: "hooks/stripe",
    secret: "STRIPE_WEBHOOK_SECRET",
    scheme: Scheme::Stripe,
    header: "stripe-signature",
    encoding: Encoding::Hex,
    prefix: "",
    timestamp: None,
    tolerance: 300,
};
const GENERIC_HOOK: Webhook = Webhook {
    script: "hooks/generic",
    secret: "HOOK_SECRET",
    scheme: Scheme::Hmac,
    header: "x-signature",
    encoding: Encoding::Base64,
    prefix: "v1=",
    timestamp: Some("x-timestamp"),
    tolerance: 60,
};

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A POST with a JSON body and the given headers.
fn post(server: &Server, path: &str, headers: &[(String, String)], body: &str) -> Answer {
    let mut all: Vec<(&str, &str)> = vec![JSON];
    all.extend(headers.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    server.request("POST", path, &all, body)
}

/// A Stripe signature made by another implementation of HMAC-SHA-256 (Python's), when there is one.
fn signed_elsewhere(secret: &str, time: i64, body: &str) -> Option<String> {
    let script = "import hmac, hashlib, sys\nsecret, t, body = sys.argv[1], sys.argv[2], sys.argv[3]\nprint('t=' + t + ',v1=' + hmac.new(secret.encode(), (t + '.' + body).encode(), hashlib.sha256).hexdigest())";
    let out = Command::new("python3").args(["-I", "-c", script, secret, &time.to_string(), body]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[test]
fn the_server_checks_every_request_before_the_script_runs() {
    let dir = hooks("hook-http", &spec("/hooks/stripe", STRIPE));
    let (stripe_secret, generic_secret) = ("whsec_3f9c1a7e5b2d", "a secret with spaces and ünïcode");
    let server = serve(&dir, "hook-http", &[("STRIPE_WEBHOOK_SECRET", stripe_secret), ("HOOK_SECRET", generic_secret)]);
    let events = |s: &Server| s.sql_int("SELECT COUNT(*) FROM events");
    let event =
        |id: &str| format!(r#"{{"id": "{id}", "type": "customer.subscription.updated", "data": {{"object": {{"customer": "cus_42", "status": "active"}}}}}}"#);
    let refused = |a: &Answer, why: &str| {
        assert_eq!(a.status, 401, "{a:?}");
        assert!(a.body.contains("\"error\":\"unauthorized\"") && a.body.contains(why), "{}", a.body);
    };

    // Rightly signed: the script runs, and reads the nested body.
    let body = event("evt_right");
    let a = post(&server, "/hooks/stripe", &sign(&STRIPE_HOOK, stripe_secret, body.as_bytes(), now_ms()), &body);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"stored\":true}"), "{a:?}");
    assert_eq!(server.sql_text("SELECT kind || ' ' || customer FROM events WHERE event_id = 'evt_right'"), "customer.subscription.updated cus_42");

    // Signed by another implementation, as Stripe's own servers would.
    let body = event("evt_python");
    match signed_elsewhere(stripe_secret, now_ms() / 1000, &body) {
        Some(value) => {
            let a = post(&server, "/hooks/stripe", &[("Stripe-Signature".to_string(), value)], &body);
            assert_eq!((a.status, a.body.as_str()), (200, "{\"stored\":true}"), "{a:?}");
        }
        None => println!("skipped: python3 not found, so no signature from another implementation was tried"),
    }
    let stored = events(&server);

    // Everything below is refused with 401, and nothing is stored.
    let body = event("evt_wrong");
    let right = sign(&STRIPE_HOOK, stripe_secret, body.as_bytes(), now_ms());
    refused(&post(&server, "/hooks/stripe", &right, &body.replace("cus_42", "cus_43")), "does not match the request's body");
    refused(&post(&server, "/hooks/stripe", &[], &body), "carries no signature header");
    refused(&post(&server, "/hooks/stripe", &sign(&STRIPE_HOOK, "whsec_another", body.as_bytes(), now_ms()), &body), "does not match");
    refused(&post(&server, "/hooks/stripe", &sign(&STRIPE_HOOK, stripe_secret, body.as_bytes(), now_ms() - 3_600_000), &body), "too far from now");
    refused(&post(&server, "/hooks/stripe", &[("stripe-signature".to_string(), "v1=00".to_string())], &body), "cannot be read");
    // A signature for the other script's secret, and one made for another body of the same length.
    refused(&post(&server, "/hooks/stripe", &sign(&STRIPE_HOOK, generic_secret, body.as_bytes(), now_ms()), &body), "does not match");
    // Who the caller claims to be changes nothing: the development header that names an actor, a cookie.
    let a = server.request("POST", "/hooks/stripe", &[JSON, ADA, ("cookie", "kumi_session=abc")], &body);
    refused(&a, "carries no signature header");
    // The check comes before the body is read: a body that is not JSON is 401 when it is not signed...
    refused(&post(&server, "/hooks/stripe", &[], "{not json"), "carries no signature header");
    assert_eq!(events(&server), stored, "a refused request stored something");
    // ...and the ordinary 400 when it is.
    let a = post(&server, "/hooks/stripe", &sign(&STRIPE_HOOK, stripe_secret, b"{not json", now_ms()), "{not json");
    assert!(a.status == 400 && a.body.contains("bad_request"), "{a:?}");

    // The generic scheme: base64, a prefix, a signed time in a header of its own.
    let body = event("evt_generic");
    let right = sign(&GENERIC_HOOK, generic_secret, body.as_bytes(), now_ms());
    assert!(right.iter().any(|(k, v)| k == "x-signature" && v.starts_with("v1=")) && right.iter().any(|(k, _)| k == "x-timestamp"), "{right:?}");
    let without = |name: &str| right.iter().filter(|(k, _)| k != name).cloned().collect::<Vec<_>>();
    refused(&post(&server, "/hooks/generic", &without("x-timestamp"), &body), "no time of signing");
    refused(&post(&server, "/hooks/generic", &without("x-signature"), &body), "carries no signature header");
    let no_prefix: Vec<(String, String)> = right.iter().map(|(k, v)| (k.clone(), v.trim_start_matches("v1=").to_string())).collect();
    refused(&post(&server, "/hooks/generic", &no_prefix, &body), "cannot be read");
    refused(&post(&server, "/hooks/generic", &sign(&GENERIC_HOOK, generic_secret, body.as_bytes(), now_ms() - 120_000), &body), "too far from now");
    // The time is signed: an old request with its time moved to now does not pass.
    let old = sign(&GENERIC_HOOK, generic_secret, body.as_bytes(), now_ms() - 120_000);
    let moved: Vec<(String, String)> =
        old.iter().map(|(k, v)| if k == "x-timestamp" { (k.clone(), (now_ms() / 1000).to_string()) } else { (k.clone(), v.clone()) }).collect();
    refused(&post(&server, "/hooks/generic", &moved, &body), "does not match");
    assert_eq!(events(&server), stored);
    let a = post(&server, "/hooks/generic", &right, &body);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"stored\":true}"), "{a:?}");
    // Sent again by the sender (webhooks are): the script's own check answers, not the server's.
    let a = post(&server, "/hooks/generic", &right, &body);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"stored\":false}"), "{a:?}");
    assert_eq!(events(&server), stored + 1);
    drop(server);

    // Without a secret the server does not start, and says which one and whose it is.
    let built = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(&dir).output().unwrap();
    let binary = String::from_utf8_lossy(&built.stdout).lines().last().unwrap().to_string();
    let db = dir.join("refused.db");
    for (set, missing, script) in
        [(("HOOK_SECRET", "x"), "STRIPE_WEBHOOK_SECRET", "hooks/stripe"), (("STRIPE_WEBHOOK_SECRET", "x"), "HOOK_SECRET", "hooks/generic")]
    {
        let out = Command::new(&binary)
            .env("KUMI_DEV", "1")
            .env("KUMI_ADDR", "127.0.0.1:0")
            .env("KUMI_DB", &db)
            .env_remove("STRIPE_WEBHOOK_SECRET")
            .env_remove("HOOK_SECRET")
            .env(set.0, set.1)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success(), "the server started without {missing}");
        assert!(said.contains(&format!("set {missing}: script {script} checks the signature of every request it is sent with it")), "{said}");
    }
    // An empty value is no secret either.
    let out = Command::new(&binary)
        .env("KUMI_DEV", "1")
        .env("KUMI_ADDR", "127.0.0.1:0")
        .env("KUMI_DB", &db)
        .env("STRIPE_WEBHOOK_SECRET", " ")
        .env("HOOK_SECRET", "x")
        .output()
        .unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("set STRIPE_WEBHOOK_SECRET"), "{out:?}");
    remove(&dir);
}

#[test]
fn token_webhook_and_input_with_payload_work_in_tests_and_live_server() {
    let token_spec = r#"kind = "action"
route = "POST /hooks/tenants/:tenant"
actor = "public"
doc = "Receive a header-token authenticated webhook for a tenant."

[webhook]
scheme = "token"
header = "x-webhook-token"
secret = "TENANT_HOOK_TOKEN"

[input]
tenant = { type = "text", min = 1, max = 64 }
source = { type = "text?", max = 32 }

[output]
tenant = "text"
kind = "text"
source = "text"
raw_has_tenant = "bool"

[effects]

[[example]]
name = "accepts route param in input alongside raw payload"
input = { tenant = "acme", source = "ci" }
payload = '{"object_kind":"push","ref":"refs/heads/main"}'
ok = { tenant = "acme", kind = "push", source = "ci", raw_has_tenant = false }

[[example]]
name = "rejects wrong token before script runs"
input = { tenant = "acme" }
payload = '{"object_kind":"push"}'
signed = false
err = "unauthorized"
"#;
    let bearer_spec = r#"kind = "action"
route = "POST /hooks/bearer/:tenant"
actor = "public"
doc = "Receive a Bearer-prefixed header-token webhook."

[webhook]
scheme = "token"
header = "authorization"
prefix = "Bearer "
secret = "BEARER_HOOK_TOKEN"
optional = true

[input]
tenant = { type = "text", min = 1, max = 64 }

[output]
tenant = "text"
kind = "text"
source = "text"
raw_has_tenant = "bool"

[effects]

[[example]]
name = "accepts prefixed token with route param and payload"
input = { tenant = "beta" }
payload = '{"object_kind":"tag_push"}'
ok = { tenant = "beta", kind = "tag_push", source = "none", raw_has_tenant = false }

[[example]]
name = "rejects wrong prefixed token"
input = { tenant = "beta" }
payload = '{"object_kind":"tag_push"}'
signed = false
err = "unauthorized"
"#;
    let body = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let kind = cx.payload.text("object_kind").unwrap_or_else(|| "unknown".to_string());
    let raw_has_tenant = cx.payload.raw().contains("tenant");
    Ok(Output {
        tenant: input.tenant,
        kind,
        source: "none".to_string(),
        raw_has_tenant,
    })
}
"#;
    let body_with_source = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let kind = cx.payload.text("object_kind").unwrap_or_else(|| "unknown".to_string());
    let raw_has_tenant = cx.payload.raw().contains("tenant");
    Ok(Output {
        tenant: input.tenant,
        kind,
        source: input.source.unwrap_or_else(|| "none".to_string()),
        raw_has_tenant,
    })
}
"#;
    let dir = app(
        "hook-token-and-route-param",
        &[
            ("schema.sql", SCHEMA),
            ("scripts/hooks/tenant/spec.toml", token_spec),
            ("scripts/hooks/tenant/body.rs", body_with_source),
            ("scripts/hooks/bearer/spec.toml", bearer_spec),
            ("scripts/hooks/bearer/body.rs", body),
        ],
    );
    // Both the fast interpreter and compiled tests pass, with raw payload untouched by route input.
    let (ok, quick) = kumi(&dir, &["test", "--quick"]);
    assert!(ok && quick.contains("in kumi's interpreter"), "{quick}");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("6 tests passed"), "{out}");
    let (ok, shown) = kumi(&dir, &["show", "hooks/tenant"]);
    assert!(ok && shown.contains("the x-webhook-token header must match TENANT_HOOK_TOKEN in constant time"), "{shown}");

    // Live server: optional secret omitted still boots (returns 401 on bearer route), token route enforces header.
    let server = serve(&dir, "hook-token-and-route-param", &[("TENANT_HOOK_TOKEN", "s3cr3t_tok")]);
    let raw = r#"{"object_kind":"push","ref":"refs/heads/main"}"#;
    let a = post(&server, "/hooks/tenants/acme?source=ci", &[("X-Webhook-Token".to_string(), "s3cr3t_tok".to_string())], raw);
    assert_eq!(a.status, 200, "{a:?}");
    assert!(
        a.body.contains("\"tenant\":\"acme\"")
            && a.body.contains("\"kind\":\"push\"")
            && a.body.contains("\"source\":\"ci\"")
            && a.body.contains("\"raw_has_tenant\":false"),
        "{a:?}"
    );
    let a = post(&server, "/hooks/tenants/acme", &[("X-Webhook-Token".to_string(), "wrong".to_string())], raw);
    assert_eq!(a.status, 401, "{a:?}");
    let a = post(&server, "/hooks/tenants/acme", &[], raw);
    assert_eq!(a.status, 401, "{a:?}");
    // Optional secret not set: refuses bearer webhook with 401 even if header is sent.
    let a = post(&server, "/hooks/bearer/beta", &[("Authorization".to_string(), "Bearer anything".to_string())], raw);
    assert_eq!(a.status, 401, "{a:?}");
    drop(server);

    // With BEARER_HOOK_TOKEN set, Bearer prefix is enforced.
    let server = serve(&dir, "hook-token-and-route-param", &[("TENANT_HOOK_TOKEN", "s3cr3t_tok"), ("BEARER_HOOK_TOKEN", "b3ar3r_tok")]);
    let a = post(&server, "/hooks/bearer/beta", &[("Authorization".to_string(), "Bearer b3ar3r_tok".to_string())], raw);
    assert_eq!(a.status, 200, "{a:?}");
    assert!(a.body.contains("\"tenant\":\"beta\"") && a.body.contains("\"kind\":\"push\""), "{a:?}");
    let a = post(&server, "/hooks/bearer/beta", &[("Authorization".to_string(), "b3ar3r_tok".to_string())], raw);
    assert_eq!(a.status, 401, "{a:?}");
    drop(server);
    remove(&dir);
}
