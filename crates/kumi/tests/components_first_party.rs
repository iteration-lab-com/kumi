//! The components this kumi carries (`components/<name>/`): each is added to a fresh copy
//! of the example app, whose whole test suite then runs with the component's own examples in
//! it; all of them together are served and used over HTTP as an adopter would use them; and
//! the same on PostgreSQL. Nothing here calls another server: requests to Stripe are answered
//! by the stand-ins in the specs.
use crate::capkit;
use crate::pgkit;
use capkit::{ADA, JSON, Server};
use kumi_rt::webhook::{Encoding, Scheme, Webhook, sign};
use pgkit::{Pg, kumi, repo, tmp, write};
use std::path::{Path, PathBuf};

/// The first four, which the HTTP test below uses together.
const FIRST: [&str; 4] = ["api-keys", "audit-log", "stripe-billing", "teams"];
/// Every component that goes into the example app as it is. (`accounts` brings a users table
/// and `admin` is told a table: `components_more.rs` has those two.)
const NAMES: [&str; 8] = ["api-keys", "audit-log", "stripe-billing", "teams", "notifications", "feature-flags", "comments", "webhooks-out"];
const ADMIN: (&str, &str) = ("x-kumi-actor", "3:admin");

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (path, name) = (e.path(), e.file_name());
        if name == ".kumi" {
            continue;
        }
        if path.is_dir() {
            copy(&path, &to.join(&name));
        } else {
            std::fs::copy(&path, to.join(&name)).unwrap();
        }
    }
}

/// A fresh copy of an example app.
fn example(name: &str, which: &str) -> PathBuf {
    let dir = tmp(name);
    copy(&repo().join("examples").join(which), &dir);
    dir
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// How many tests a passing `kumi test` says it ran.
/// The version a component's own manifest gives it.
fn version(name: &str) -> i64 {
    let manifest: toml::Table = read(&repo().join("components").join(name), "component.toml").parse().unwrap();
    manifest["version"].as_integer().unwrap()
}

fn tests_passed(out: &str) -> usize {
    let line = out.lines().find(|l| l.contains("tests passed")).unwrap_or_else(|| panic!("no count in:\n{out}"));
    line.split(" tests passed").next().unwrap().rsplit(' ').next().unwrap().parse().unwrap_or_else(|_| panic!("{line}"))
}

#[test]
fn every_component_is_a_complete_folder_and_is_listed() {
    let (ok, listed) = kumi(Path::new("."), &["components"]);
    assert!(ok, "{listed}");
    let mut all: Vec<String> = std::fs::read_dir(repo().join("components"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    all.sort();
    assert!(NAMES.iter().all(|n| all.iter().any(|a| a == n)), "{all:?}");
    for name in all.iter().map(String::as_str) {
        let dir = repo().join("components").join(name);
        let manifest: toml::Table = read(&dir, "component.toml").parse().unwrap();
        assert_eq!(manifest["name"].as_str(), Some(name));
        let summary = manifest["summary"].as_str().unwrap();
        assert!(listed.lines().any(|l| l.starts_with(name) && l.contains(summary)), "`{name}` is not listed with its summary:\n{listed}");
        // Written for both databases: the schema again under postgres/, and nothing in SQLite's dialect there.
        assert_eq!(manifest["databases"].as_array().map(|a| a.len()), Some(2), "{name}");
        // (A component that brings no table, as `admin` does, has no schema to write twice.)
        if dir.join("schema.sql").exists() {
            let pg = read(&dir, "postgres/schema.sql");
            // (`search` brings a full-text table on SQLite and only an index on PostgreSQL.)
            assert!(!pg.contains("INTEGER") && (pg.contains("BIGINT") || !pg.contains("CREATE TABLE")), "{name}: {pg}");
            // Its own tables point at no table of the app: it fits whatever the users table is called.
            let schema = read(&dir, "schema.sql");
            for target in schema.split("REFERENCES ").skip(1).map(|rest| rest.split([' ', '(']).next().unwrap_or("")) {
                assert!(schema.contains(&format!("CREATE TABLE {target} (")), "{name}: a table points at `{target}`, which is not the component's own");
            }
        }
        // A README for the agent that adopts it: what to do after adding, what is safe to change.
        let readme = read(&dir, "README.md");
        for part in ["## What was added", "## After adding", "## What is safe to change", "The files are yours now"] {
            assert!(readme.contains(part), "{name}: README.md has no `{part}`");
        }
        // Every script it brings is named in the README.
        for shard in std::fs::read_dir(dir.join("scripts")).unwrap().flatten() {
            for script in std::fs::read_dir(shard.path()).unwrap().flatten() {
                let id = format!("{}/{}", shard.file_name().to_string_lossy(), script.file_name().to_string_lossy());
                assert!(readme.contains(&format!("`{id}`")), "{name}: README.md does not mention `{id}`");
            }
        }
    }
}

#[test]
fn each_component_is_added_to_the_example_app_and_the_whole_suite_passes() {
    let before = {
        let dir = example("first-party-plain", "invoicing");
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    for name in NAMES {
        let dir = example(&format!("first-party-{name}"), "invoicing");
        // What it says before it writes: nothing is hidden in a dry run.
        let (ok, dry) = kumi(&dir, &["add", name, "--dry-run"]);
        assert!(ok && dry.contains("what it can reach, by its scripts' specs:") && dry.contains("tables of the app it reads: none · writes: none"), "{dry}");
        let (ok, out) = kumi(&dir, &["add", name]);
        assert!(ok && out.contains("kumi add: ok"), "{name}:\n{out}");
        assert!(!out.contains("warning"), "{name}: the component's code compiles with a warning:\n{out}");
        // The app's own tests and the component's, in the app.
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{name}:\n{out}");
        let after = tests_passed(&out);
        assert!(after >= before + 8, "{name}: {before} tests before, {after} with the component");
        println!("{name}: {before} tests before, {after} with it");
        // The copy it was made from, and the lock.
        assert!(dir.join("components").join(name).join("README.md").exists());
        let lock: toml::Table = read(&dir, "components.lock").parse().unwrap();
        assert_eq!((lock[name]["version"].as_integer(), lock[name]["source"].as_str()), (Some(version(name)), Some("kumi")));
    }
    // What `stripe-billing` reaches is said before it is added.
    let dir = example("first-party-reach", "invoicing");
    let (ok, dry) = kumi(&dir, &["add", "stripe-billing", "--dry-run"]);
    assert!(ok, "{dry}");
    for said in [
        "other servers: api.stripe.com (sent STRIPE_KEY with every request; from stripe/checkout, stripe/portal)",
        "incoming webhook: stripe/webhook takes requests signed with STRIPE_WEBHOOK_SECRET",
        "tables it brings: stripe_customers, stripe_events, stripe_subscriptions",
    ] {
        assert!(dry.contains(said), "missing `{said}` in:\n{dry}");
    }
    assert!(!dir.join("components").exists() && !dir.join("components.lock").exists());
}

const STRIPE_HOOK: Webhook = Webhook {
    script: "stripe/webhook",
    secret: "STRIPE_WEBHOOK_SECRET",
    scheme: Scheme::Stripe,
    header: "stripe-signature",
    encoding: Encoding::Hex,
    prefix: "",
    timestamp: None,
    tolerance: 300,
};

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

fn stripe_event(server: &Server, secret: &str, body: &str) -> capkit::Answer {
    let headers = sign(&STRIPE_HOOK, secret, body.as_bytes(), now_ms());
    let mut all: Vec<(&str, &str)> = vec![JSON];
    all.extend(headers.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    server.request("POST", "/stripe/webhook", &all, body)
}

/// The text value of a key in a small JSON answer.
fn field(body: &str, key: &str) -> String {
    kumi_rt::json::parse(body).ok().and_then(|j| j.get(key).and_then(|v| v.as_str()).map(str::to_string)).unwrap_or_else(|| panic!("no `{key}` in {body}"))
}

#[test]
fn the_components_together_serve_an_adopter_over_http() {
    let dir = example("first-party-all", "invoicing");
    for name in FIRST {
        let (ok, out) = kumi(&dir, &["add", name]);
        assert!(ok, "{name}:\n{out}");
    }
    // "A helper other scripts call" is a query the calling script holds: the README's snippet,
    // pasted into a script of the app, with an example that makes the record part of its contract.
    let spec = read(&dir, "scripts/invoices/void/spec.toml")
        .replace("write = [\"invoices\"]", "write = [\"invoices\", \"audit_log\"]")
        .replace(
            "[[example]]\nname = \"voids a draft\"",
            "[query.audit]\nsql = \"INSERT INTO audit_log (at_ms, actor_id, action, subject, detail) VALUES (:at_ms, :actor_id, :action, :subject, :detail)\"\nargs = { at_ms = \"int\", actor_id = \"int?\", action = \"text\", subject = \"text\", detail = \"text\" }\nreturns = \"exec\"\n\n[[example]]\nname = \"voids a draft\"",
        )
        .replace(
            "db = [\n  { sql = \"SELECT status FROM invoices WHERE id = 1\", is = \"void\" },",
            "db = [\n  { sql = \"SELECT action || ' by ' || actor_id FROM audit_log WHERE subject = 'invoice:1'\", is = \"invoice.void by 7\" },\n  { sql = \"SELECT status FROM invoices WHERE id = 1\", is = \"void\" },",
        )
        .replace(
            "err = \"has_payments\"\ndb = [{ sql = \"SELECT status FROM invoices WHERE id = 1\", is = \"sent\" }]",
            "err = \"has_payments\"\ndb = [{ sql = \"SELECT status FROM invoices WHERE id = 1\", is = \"sent\" }, { sql = \"SELECT COUNT(*) FROM audit_log\", is = 0 }]",
        );
    assert!(
        spec.contains("[query.audit]") && spec.contains("invoice.void by 7") && spec.contains("FROM audit_log\", is = 0"),
        "the example app's void script changed: adjust this test\n{spec}"
    );
    write(&dir, "scripts/invoices/void/spec.toml", &spec);
    let body = read(&dir, "scripts/invoices/void/body.rs").replace(
        "    cx.db.mark_void(invoice.id)?;\n",
        "    cx.db.mark_void(invoice.id)?;\n    cx.db.audit(cx.now, Some(cx.actor.id), \"invoice.void\", &format!(\"invoice:{}\", invoice.id), \"\")?;\n",
    );
    assert!(body.contains("cx.db.audit("), "{body}");
    write(&dir, "scripts/invoices/void/body.rs", &body);
    // The step `api-keys` leaves to its adopter: how a key becomes a caller.
    let toml = read(&dir, "kumi.toml")
        + "\n[api_keys]\nquery = \"SELECT user_id FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL\"\nused = \"UPDATE api_keys SET last_used_ms = :now WHERE key_hash = :key_hash\"\n";
    write(&dir, "kumi.toml", &toml);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    // The four share one app without getting in each other's way: nothing of one is another's.
    let (ok, status) = kumi(&dir, &["component", "status"]);
    assert!(ok && FIRST.iter().all(|n| status.contains(&format!("{n} {} (first-party) · up to date", version(n)))), "{status}");
    assert_eq!(status.matches("0 changed in the app · 0 removed").count(), 4, "{status}");

    let secret = "whsec_test_4b1e";
    let server = capkit::serve(&dir, "first-party-all", &[("KUMI_HTTP", "off"), ("STRIPE_WEBHOOK_SECRET", secret)]);
    let json = |method: &str, path: &str, who: &[(&str, &str)], body: &str| {
        let mut headers = vec![JSON];
        headers.extend_from_slice(who);
        server.request(method, path, &headers, body)
    };
    let page = |path: &str, who: (&str, &str)| server.request("GET", path, &[("accept", "text/html"), who], "");

    // --- api-keys: a key is given once, is the caller where a script takes it, and stops when revoked.
    let made = json("POST", "/api-keys", &[ADA], r#"{"name": "CI"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let key = field(&made.body, "key");
    assert!(key.starts_with("ek_") && key.len() == 35, "{key}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM api_keys WHERE key_hash = '' OR key_hash LIKE 'ek%'"), 0);
    assert_eq!(server.sql_text("SELECT key_hash FROM api_keys WHERE id = 1"), kumi_rt::sha::sha256_hex(&key), "what is stored is the key's SHA-256");
    // With [api_keys] in kumi.toml (the one step the component leaves to its adopter, done
    // below before the server was built), the key is the caller in `Authorization: Bearer`.
    let bearer = format!("Bearer {key}");
    let who = json("POST", "/api/whoami", &[("authorization", &bearer)], "{}");
    assert_eq!((who.status, who.body.as_str()), (200, "{\"user_id\":1}"), "{who:?}");
    let nobody = json("POST", "/api/whoami", &[("authorization", "Bearer ek_00000000000000000000000000000000")], "{}");
    assert_eq!(nobody.status, 401, "{nobody:?}");
    assert_eq!(json("POST", "/api/whoami", &[], "{}").status, 401);
    // And for a script of the app that knows nothing of keys: Ada's invoices, and not Grace's.
    let mine = server.request("GET", "/invoices/1", &[("accept", "application/json"), ("authorization", &bearer)], "");
    assert!(mine.status == 200 && mine.body.contains("\"customer_name\":\"Northwind\""), "{mine:?}");
    assert_eq!(server.request("GET", "/invoices/3", &[("accept", "application/json"), ("authorization", &bearer)], "").status, 404);
    // A key that is wrong is nobody, also next to a header that would sign someone in.
    assert_eq!(json("POST", "/api/whoami", &[("authorization", "Bearer ek_ffffffffffffffffffffffffffffffff"), ("cookie", "kumi_session=x")], "{}").status, 401);
    // Its use was noted.
    assert!(server.sql_int("SELECT COUNT(*) FROM api_keys WHERE last_used_ms IS NOT NULL") == 1);
    let list = page("/api-keys", ADA);
    assert!(list.status == 200 && list.body.contains("CI") && list.body.contains(&key[..7]) && !list.body.contains(&key), "{}", list.body);
    assert!(list.body.contains("/static/api_keys.js"), "{}", list.body);
    assert_eq!(server.request("GET", "/static/api_keys.js", &[], "").status, 200);
    let revoked = json("POST", "/api-keys/1/revoke", &[ADA], "{}");
    assert_eq!(revoked.status, 200, "{revoked:?}");
    let after = json("POST", "/api/whoami", &[("authorization", &bearer)], "{}");
    assert_eq!(after.status, 401, "a revoked key was accepted: {after:?}");

    // --- audit-log: the app's own script leaves a record, and an admin reads it.
    let voided = json("POST", "/invoices/1/void", &[ADA], "{}");
    assert_eq!(voided.status, 200, "{voided:?}");
    let log = page("/audit", ADMIN);
    assert!(
        log.status == 200 && log.body.contains("invoice.void") && log.body.contains("user 1") && log.body.contains("/audit?subject=invoice%3A1"),
        "{}",
        log.body
    );
    assert_eq!(page("/audit", ADA).status, 403, "the log is for admins");
    let filtered = page("/audit?subject=invoice:2", ADMIN);
    assert!(filtered.body.contains("Nothing recorded for this subject."), "{}", filtered.body);

    // --- stripe-billing: a checkout, then Stripe's events, then the billing page.
    let before = page("/billing", ADA);
    assert!(before.body.contains("You have no subscription.") && before.body.contains("data-billing-post=\"/billing/checkout\""), "{}", before.body);
    let checkout = json("POST", "/billing/checkout", &[ADA], "{}");
    assert_eq!(checkout.status, 200, "{checkout:?}");
    assert!(field(&checkout.body, "url").starts_with("https://checkout.stripe.com/"), "{}", checkout.body);
    assert_eq!(json("POST", "/billing/portal", &[ADA], "{}").status, 409, "nothing to manage before a checkout completed");
    // An event nobody signed changes nothing.
    let forged = json(
        "POST",
        "/stripe/webhook",
        &[],
        r#"{"id": "evt_forged", "type": "checkout.session.completed", "data": {"object": {"client_reference_id": "1", "customer": "cus_evil"}}}"#,
    );
    assert_eq!(forged.status, 401, "{forged:?}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM stripe_customers") + server.sql_int("SELECT COUNT(*) FROM stripe_events"), 0);
    // Stripe's own: the checkout completed, and the subscription it made.
    let created = now_ms() / 1000;
    let done = format!(
        r#"{{"id": "evt_1", "type": "checkout.session.completed", "created": {created}, "data": {{"object": {{"id": "cs_test_1", "client_reference_id": "1", "metadata": {{"kumi_user": "1"}}, "customer": "cus_1", "subscription": "sub_1"}}}}}}"#
    );
    // Signed, but of a checkout this app did not start: a payment link of the same account,
    // whose buyer wrote a user's id into its address. It ties nobody (review 3, S1).
    let link = format!(
        r#"{{"id": "evt_link", "type": "checkout.session.completed", "created": {created}, "data": {{"object": {{"id": "cs_link", "client_reference_id": "1", "customer": "cus_buyer"}}}}}}"#
    );
    let a = stripe_event(&server, secret, &link);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"handled\":false}"), "{a:?}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM stripe_customers"), 0, "a buyer tied their customer to a user");
    let a = stripe_event(&server, secret, &done);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"handled\":true}"), "{a:?}");
    let sub = format!(
        r#"{{"id": "evt_2", "type": "customer.subscription.created", "created": {created}, "data": {{"object": {{"id": "sub_1", "customer": "cus_1", "status": "active", "current_period_end": {}, "items": {{"data": [{{"price": {{"id": "price_replace_me"}}}}]}}}}}}}}"#,
        created + 30 * 86_400
    );
    let a = stripe_event(&server, secret, &sub);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"handled\":true}"), "{a:?}");
    // Delivered again: taken, and done once.
    let a = stripe_event(&server, secret, &sub);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"handled\":false}"), "{a:?}");
    assert_eq!(server.sql_text("SELECT customer FROM stripe_customers WHERE user_id = 1"), "cus_1");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM stripe_subscriptions"), 1);
    let billing = page("/billing", ADA);
    assert!(
        billing.body.contains("<strong>active</strong>")
            && billing.body.contains("price_replace_me")
            && billing.body.contains("data-billing-post=\"/billing/portal\""),
        "{}",
        billing.body
    );
    assert!(!billing.body.contains("data-billing-post=\"/billing/checkout\""), "{}", billing.body);
    // Someone else sees nothing of it.
    assert!(page("/billing", ("x-kumi-actor", "2:user")).body.contains("You have no subscription."));
    let portal = json("POST", "/billing/portal", &[ADA], "{}");
    assert!(portal.status == 200 && field(&portal.body, "url").starts_with("https://billing.stripe.com/"), "{portal:?}");
    assert_eq!(server.request("GET", "/static/stripe_billing.js", &[], "").status, 200);

    // --- teams: a team, an invitation by mail, and the invited user joining with its link.
    const GRACE: (&str, &str) = ("x-kumi-actor", "2:user");
    let made = json("POST", "/teams", &[ADA], r#"{"name": "Crew"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let team = kumi_rt::json::parse(&made.body).unwrap().get("id").and_then(|v| v.as_int()).unwrap();
    assert_eq!(page(&format!("/teams/{team}"), GRACE).status, 404, "a team is not shown to someone outside it");
    let invited = json("POST", &format!("/teams/{team}/invitations"), &[ADA], r#"{"email": "grace@example.com", "role": "admin"}"#);
    assert_eq!(invited.status, 200, "{invited:?}");
    // The link is in the mail and nowhere else: the database holds its hash.
    let mail = server.sql_text("SELECT body FROM kumi_outbox WHERE to_addr = 'grace@example.com'");
    let token =
        mail.split("/join-team?token=").nth(1).and_then(|rest| rest.split_whitespace().next()).unwrap_or_else(|| panic!("no link in: {mail}")).to_string();
    assert_eq!(token.len(), 32, "{mail}");
    assert_eq!(server.sql_text("SELECT token_hash FROM team_invitations WHERE email = 'grace@example.com'"), kumi_rt::sha::sha256_hex(&token));
    let offer = page(&format!("/join-team?token={token}"), GRACE);
    assert!(offer.status == 200 && offer.body.contains("<strong>Crew</strong> as admin"), "{}", offer.body);
    let joined = json("POST", "/join-team", &[GRACE], &format!(r#"{{"token": "{token}"}}"#));
    assert_eq!(joined.status, 200, "{joined:?}");
    let again = json("POST", "/join-team", &[("x-kumi-actor", "3:user")], &format!(r#"{{"token": "{token}"}}"#));
    assert_eq!(again.status, 404, "an invitation works once: {again:?}");
    let shown = page(&format!("/teams/{team}"), GRACE);
    assert!(shown.status == 200 && shown.body.contains("You are admin of this team.") && shown.body.contains("user 2 (you)"), "{}", shown.body);
    // The owner makes them a member again, and it holds at once: no new session is needed for a role in a row.
    let demoted = json("POST", &format!("/teams/{team}/members/2/role"), &[ADA], r#"{"role": "member"}"#);
    assert_eq!(demoted.status, 200, "{demoted:?}");
    let refused = json("POST", &format!("/teams/{team}/invitations"), &[GRACE], r#"{"email": "someone@example.com"}"#);
    assert_eq!(refused.status, 403, "{refused:?}");
}

#[test]
fn the_components_are_added_to_the_example_app_on_postgres() {
    let Some(pg) = Pg::start("first-party-pg") else { return };
    let dir = example("first-party-pg-app", "invoicing-pg");
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "the example before: {out}");
    let before = tests_passed(&out);
    for name in NAMES {
        let (ok, out) = pg.kumi(&dir, &["add", name]);
        assert!(ok && out.contains("kumi add: ok"), "{name}:\n{out}");
    }
    let schema = read(&dir, "schema.sql");
    assert!(
        schema.contains("CREATE TABLE api_keys (\n  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY")
            && schema.contains("CREATE TABLE stripe_customers (\n  user_id BIGINT PRIMARY KEY"),
        "{schema}"
    );
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let after = tests_passed(&out);
    assert!(after >= before + 80, "{before} tests before, {after} with the components");
    println!("postgres: {before} tests before, {after} with the components");
}
