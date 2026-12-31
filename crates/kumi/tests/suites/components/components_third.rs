//! The components of the third round, each used the way an adopter uses it: added to a copy
//! of the example app, the whole suite run, then served and called over HTTP; and added on
//! PostgreSQL. The sign-in components expect a users table that says when an address was
//! confirmed (`verified_ms`), as the `accounts` component's does: the example's table gets
//! that column first, which is the step `kumi add` names when it is missing.
//! Nothing leaves the machine: a served app is started with `KUMI_HTTP=off`, so requests
//! to other servers are answered with what the scripts' specs declare.
use crate::capkit;
use crate::pgkit;
use capkit::{Answer, JSON, Server};
use pgkit::{Pg, kumi, repo, tmp, write};
use std::path::{Path, PathBuf};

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

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

/// A fresh copy of an example app.
fn example(name: &str, which: &str) -> PathBuf {
    let dir = tmp(name);
    copy(&repo().join("examples").join(which), &dir);
    dir
}

/// The example's users table with `verified_ms`, and Ada's address confirmed in the seed.
fn with_confirmed_addresses(dir: &Path) {
    let schema = read(dir, "schema.sql");
    let line = schema.lines().find(|l| l.trim_start().starts_with("password_hash ")).unwrap_or_else(|| panic!("no password_hash in:\n{schema}")).to_string();
    let int = if schema.contains("BIGINT") { "BIGINT" } else { "INTEGER" };
    let with = schema.replacen(
        &line,
        &format!("{},\n  -- When the address was shown to be theirs. NULL until then.\n  verified_ms {int}", line.trim_end_matches(',')),
        1,
    );
    assert_ne!(schema, with);
    write(dir, "schema.sql", &with);
    write(dir, "seed.sql", &(read(dir, "seed.sql") + "\nUPDATE users SET verified_ms = 1 WHERE id = 1;\n"));
}

/// How many tests a passing `kumi test` says it ran.
fn tests_passed(out: &str) -> usize {
    let line = out.lines().find(|l| l.contains("tests passed")).unwrap_or_else(|| panic!("no count in:\n{out}"));
    line.split(" tests passed").next().unwrap().rsplit(' ').next().unwrap().parse().unwrap_or_else(|_| panic!("{line}"))
}

/// Add a component and run the app's whole suite; how many tests it has then.
fn add_and_test(dir: &Path, name: &str, more: &[&str]) -> usize {
    let mut args = vec!["add", name];
    args.extend_from_slice(more);
    let (ok, out) = kumi(dir, &args);
    assert!(ok && out.contains("kumi add: ok"), "{name}:\n{out}");
    assert!(!out.contains("warning"), "{name}: the component's code compiles with a warning:\n{out}");
    let (ok, out) = kumi(dir, &["test"]);
    assert!(ok, "{name}:\n{out}");
    tests_passed(&out)
}

/// The same on PostgreSQL, where there is one: the example's PostgreSQL twin, prepared by `prepare`.
fn add_and_test_on_postgres(tag: &str, names: &[&str], more: &[&str], prepare: impl Fn(&Path)) {
    let Some(pg) = Pg::start(tag) else { return };
    let dir = example(&format!("{tag}-app"), "invoicing-pg");
    prepare(&dir);
    for name in names {
        let mut args = vec!["add", name];
        args.extend_from_slice(more);
        let (ok, out) = pg.kumi(&dir, &args);
        assert!(ok && out.contains("kumi add: ok"), "{name} on postgres:\n{out}");
    }
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{names:?} on postgres:\n{out}");
    println!("postgres: {} tests with {names:?}", tests_passed(&out));
}

fn post(server: &Server, path: &str, who: &[(&str, &str)], body: &str) -> Answer {
    let mut headers = vec![JSON];
    headers.extend_from_slice(who);
    server.request("POST", path, &headers, body)
}

fn page(server: &Server, path: &str, who: &[(&str, &str)]) -> Answer {
    let mut headers = vec![("accept", "text/html")];
    headers.extend_from_slice(who);
    server.request("GET", path, &headers, "")
}

/// A text field of a JSON answer.
fn field(body: &str, name: &str) -> String {
    body.split(&format!("\"{name}\":\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no {name} in {body}")).to_string()
}

const ADA: (&str, &str) = ("x-kumi-actor", "1:user");
const GRACE: (&str, &str) = ("x-kumi-actor", "2:user");
const BROWSER: &str = "0123456789abcdef0123456789abcdef";

// ---------------------------------------------------------------------------------------
// oauth-signin
// ---------------------------------------------------------------------------------------

/// Begin a sign-in with `provider` in this "browser"; the state the provider would send back.
fn begin(server: &Server, provider: &str, who: &[(&str, &str)], browser: &str) -> String {
    let begun = post(server, "/oauth/start", who, &format!(r#"{{"provider": "{provider}", "browser": "{browser}"}}"#));
    assert_eq!(begun.status, 200, "{begun:?}");
    let url = field(&begun.body, "url");
    assert!(url.starts_with("https://") && url.contains("code_challenge_method=S256") && url.contains(&format!("/oauth/callback/{provider}")), "{url}");
    url.split("state=").nth(1).and_then(|r| r.split('&').next()).unwrap().to_string()
}

#[test]
fn an_outside_account_signs_in_the_user_whose_address_both_sides_confirmed() {
    let dir = example("third-oauth", "invoicing");
    // Without the column the component says which one it needs, and nothing is written.
    let (ok, out) = kumi(&dir, &["add", "oauth-signin"]);
    assert!(!ok && out.contains("E054") && out.contains("verified_ms"), "{out}");
    with_confirmed_addresses(&dir);
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let (ok, dry) = kumi(&dir, &["add", "oauth-signin", "--dry-run"]);
    assert!(ok && dry.contains("oauth2.googleapis.com (sent GOOGLE_CLIENT_SECRET") && dry.contains("api.github.com (no secret"), "{dry}");
    let after = add_and_test(&dir, "oauth-signin", &[]);
    assert!(after >= before + 50, "{before} tests before, {after} with oauth-signin");

    let secrets = [("KUMI_HTTP", "off"), ("GOOGLE_CLIENT_SECRET", "g-secret"), ("GITHUB_CLIENT_SECRET", "h-secret"), ("OIDC_CLIENT_SECRET", "o-secret")];
    let server = capkit::serve(&dir, "third-oauth", &secrets);
    // The page a provider sends the browser back to takes whatever the provider adds to the address.
    let back = page(&server, "/oauth/callback/google?code=4%2Fabc&state=xyz&scope=email+openid&authuser=0&prompt=none", &[]);
    assert!(
        back.status == 200 && back.body.contains("data-oauth-finish=\"/oauth/finish/google\"") && back.body.contains("/static/oauth_signin.js"),
        "{back:?}"
    );
    assert_eq!(server.request("GET", "/static/oauth_signin.js", &[], "").status, 200);
    assert_eq!(page(&server, "/oauth/callback/elsewhere", &[]).status, 422);

    // Google says: sub-1, ada@example.com, confirmed (the spec's own stand-in answer). Ada's
    // address is confirmed here too: she is signed in, and the account is tied to her.
    let state = begin(&server, "google", &[], BROWSER);
    assert_eq!(
        server.sql_text("SELECT state_hash FROM oauth_states ORDER BY id DESC LIMIT 1"),
        kumi_rt::sha::sha256_hex(&state),
        "the state is stored as its hash"
    );
    // Not from another browser, and not with a state that was never given out.
    let other = post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "ffffffffffffffffffffffffffffffff"}}"#));
    assert_eq!(other.status, 400, "{other:?}");
    let forged =
        post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "00000000000000000000000000000000", "browser": "{BROWSER}"}}"#));
    assert_eq!(forged.status, 400, "{forged:?}");
    let done = post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!((done.status, done.body.as_str()), (200, "{\"user_id\":1}"), "{done:?}");
    let cookie = done.cookie();
    assert_eq!(server.sql_text("SELECT provider || ' ' || subject || ' ' || email FROM oauth_identities WHERE user_id = 1"), "google sub-1 ada@example.com");
    // The session is hers: a page of the app, and her list of ways to sign in.
    assert_eq!(server.request("GET", "/invoices/1", &[("accept", "application/json"), ("cookie", &cookie)], "").status, 200);
    let ways = page(&server, "/account/sign-in", &[("cookie", &cookie)]);
    assert!(
        ways.status == 200 && ways.body.contains("<strong>google</strong> ada@example.com") && ways.body.contains("data-oauth-provider=\"github\""),
        "{}",
        ways.body
    );
    // A state works once.
    let again = post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!(again.status, 400, "{again:?}");

    // GitHub says: account 4711, primary address ada@example.com, confirmed. The same user, a second tie.
    let state = begin(&server, "github", &[], BROWSER);
    let done = post(&server, "/oauth/finish/github", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!((done.status, done.body.as_str()), (200, "{\"user_id\":1}"), "{done:?}");
    assert_eq!(server.sql_text("SELECT subject FROM oauth_identities WHERE provider = 'github'"), "4711");
    // A state begun for one provider does not finish another.
    let state = begin(&server, "github", &[], BROWSER);
    let crossed = post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!(crossed.status, 400, "{crossed:?}");

    // Grace begins while signed in, to tie an account to herself; the account the provider
    // names is Ada's here already, so it is refused and stays Ada's.
    let state = begin(&server, "google", &[GRACE], BROWSER);
    let taken = post(&server, "/oauth/finish/google", &[GRACE], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!(taken.status, 409, "{taken:?}");
    // And a sign-in begun by her is not finished by a visitor.
    let state = begin(&server, "google", &[GRACE], BROWSER);
    let visitor = post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!(visitor.status, 400, "{visitor:?}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM oauth_identities WHERE user_id = 2"), 0);

    // Ada removes a tie; someone else's is not hers to remove.
    let id = server.sql_int("SELECT id FROM oauth_identities WHERE provider = 'github'");
    assert_eq!(post(&server, &format!("/oauth/identities/{id}/remove"), &[GRACE], "{}").status, 404);
    assert_eq!(post(&server, &format!("/oauth/identities/{id}/remove"), &[ADA], "{}").status, 200);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM oauth_identities"), 1);
}

#[test]
fn an_outside_account_does_not_open_an_account_whose_address_nobody_confirmed_here() {
    let dir = example("third-oauth-unconfirmed", "invoicing");
    with_confirmed_addresses(&dir);
    // Ada's address is NOT confirmed here in this app: the row could be anyone's.
    write(&dir, "seed.sql", &read(&dir, "seed.sql").replace("UPDATE users SET verified_ms = 1 WHERE id = 1;", ""));
    let (ok, out) = kumi(&dir, &["add", "oauth-signin"]);
    assert!(ok, "{out}");
    let secrets = [("KUMI_HTTP", "off"), ("GOOGLE_CLIENT_SECRET", "g"), ("GITHUB_CLIENT_SECRET", "h"), ("OIDC_CLIENT_SECRET", "o")];
    let server = capkit::serve(&dir, "third-oauth-unconfirmed", &secrets);
    let state = begin(&server, "google", &[], BROWSER);
    let done = post(&server, "/oauth/finish/google", &[], &format!(r#"{{"code": "c", "state": "{state}", "browser": "{BROWSER}"}}"#));
    assert_eq!(done.status, 404, "{done:?}");
    assert!(done.header("set-cookie").is_none(), "a refused sign-in set a cookie: {done:?}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM oauth_identities"), 0);
}

#[test]
fn oauth_signin_is_added_on_postgres() {
    add_and_test_on_postgres("third-oauth-pg", &["oauth-signin"], &[], with_confirmed_addresses);
}

// ---------------------------------------------------------------------------------------
// two-factor
// ---------------------------------------------------------------------------------------

/// A small app with one table, one script, a layout called `main` and no users table.
fn plain(name: &str) -> PathBuf {
    let dir = tmp(name);
    write(&dir, "kumi.toml", "name = \"notes\"\nformat = 1\nschema = \"schema.sql\"\nseed = \"seed.sql\"\n");
    write(
        &dir,
        "schema.sql",
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, owner_id INTEGER NOT NULL, body TEXT NOT NULL);\nCREATE INDEX notes_owner ON notes (owner_id, id);\n",
    );
    write(&dir, "seed.sql", "INSERT INTO notes (id, owner_id, body) VALUES (1, 1, 'first');\n");
    write(&dir, "layouts/main.html", "<!doctype html><title>{{ title }}</title><main>{{ content }}</main>\n");
    pgkit::script(
        &dir,
        "notes/add",
        "kind = \"action\"\nroute = \"POST /notes\"\nactor = \"user\"\ndoc = \"Add a note.\"\n\n[input]\nbody = { type = \"text\", min = 1, max = 500 }\n\n[output]\nadded = \"bool\"\n\n[effects]\nwrite = [\"notes\"]\n\n[query.insert]\nsql = \"INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)\"\nargs = { owner_id = \"int\", body = \"text\" }\nreturns = \"exec\"\n\n[[example]]\nname = \"adds a note\"\ninput = { body = \"hello\" }\nok = { added = true }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.db.insert(cx.actor.id, &input.body)?;\n    Ok(Output { added: true })\n}\n",
    );
    dir
}

/// "The second step" of the two-factor README, done to a sign-in script that ends in
/// `cx.session.sign_in(<user>.id, &<user>.role); Ok(Output { user_id: <user>.id })`.
fn owe_the_second_step(dir: &Path, script: &str) {
    let spec = read(dir, &format!("scripts/{script}/spec.toml"));
    let queries = "[query.second_step]\nsql = \"SELECT user_id FROM two_factor WHERE user_id = :user_id AND confirmed_ms IS NOT NULL\"\nargs = { user_id = \"int\" }\nreturns = \"scalar:int?\"\n\n[query.owe_second_step]\nsql = \"INSERT INTO two_factor_challenges (user_id, role, token_hash, created_ms, expires_ms) VALUES (:user_id, :role, :token_hash, :now, :expires_ms)\"\nargs = { user_id = \"int\", role = \"text\", token_hash = \"text\", now = \"int\", expires_ms = \"int\" }\nreturns = \"exec\"\n\n";
    let wired = spec
        .replacen("read = [\"users\"]\n", "read = [\"users\", \"two_factor\"]\nwrite = [\"two_factor_challenges\"]\n", 1)
        .replacen("user_id = \"int\"\n", "user_id = \"int\"\nchallenge = \"text\"\n", 1)
        .replacen("redirect = \"/account\"", "redirect = \"/login/second?challenge={challenge}\"", 1)
        .replacen("[[example]]", &format!("{queries}[[example]]"), 1);
    assert!(
        wired.contains("two_factor_challenges")
            && wired.contains("challenge = \"text\"")
            && wired.contains("/login/second?challenge=")
            && wired.contains("[query.owe_second_step]"),
        "{script} changed: adjust this test\n{wired}"
    );
    write(dir, &format!("scripts/{script}/spec.toml"), &wired);
    let body = read(dir, &format!("scripts/{script}/body.rs"));
    let wired = body.replace(
        "    cx.session.sign_in(user.id, &user.role);\n    Ok(Output { user_id: user.id })",
        "    if cx.db.second_step(user.id)?.is_some() {\n        let challenge = cx.rng.token();\n        cx.db.owe_second_step(user.id, &user.role, &sha256_hex(&challenge), cx.now, cx.now + 5 * 60_000)?;\n        return Ok(Output { user_id: 0, challenge });\n    }\n    cx.session.sign_in(user.id, &user.role);\n    Ok(Output { user_id: user.id, challenge: String::new() })",
    );
    assert_ne!(body, wired, "{script} changed: adjust this test");
    write(dir, &format!("scripts/{script}/body.rs"), &wired);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

#[test]
fn a_second_step_is_owed_at_sign_in_once_it_is_turned_on() {
    // The example app takes the component as it is: it expects nothing of the users table.
    let example_dir = example("third-2fa-example", "invoicing");
    let before = {
        let (ok, out) = kumi(&example_dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let after = add_and_test(&example_dir, "two-factor", &[]);
    assert!(after >= before + 30, "{before} tests before, {after} with two-factor");

    // With accounts, and the README's step done to its sign-in script.
    let dir = plain("third-2fa");
    add_and_test(&dir, "accounts", &[]);
    add_and_test(&dir, "two-factor", &[]);
    owe_the_second_step(&dir, "accounts/login");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let server = capkit::serve(&dir, "third-2fa", &[]);
    let login = || post(&server, "/login", &[], r#"{"email": "lin@example.com", "password": "correct horse battery"}"#);

    let made = post(&server, "/signup", &[], r#"{"email": "lin@example.com", "name": "Lin", "password": "correct horse battery"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let cookie = made.cookie();
    let me = [("cookie", cookie.as_str())];
    // Without a second step a password signs in as before, and says so.
    let plain_login = login();
    assert_eq!((plain_login.status, plain_login.body.as_str()), (200, "{\"user_id\":3,\"challenge\":\"\"}"), "{plain_login:?}");

    // Turning it on: a secret, once; nothing is on until a code was confirmed.
    let begun = post(&server, "/account/two-factor/begin", &me, "{}");
    assert_eq!(begun.status, 200, "{begun:?}");
    let secret = field(&begun.body, "secret");
    assert!(secret.len() == 32 && field(&begun.body, "uri").starts_with("otpauth://totp/") && field(&begun.body, "uri").contains(&secret), "{}", begun.body);
    assert!(!page(&server, "/account/two-factor", &me).body.contains(&secret), "the settings page prints the secret");
    assert_eq!(login().body, "{\"user_id\":3,\"challenge\":\"\"}", "a secret nobody confirmed is no second step");
    assert_eq!(post(&server, "/account/two-factor/confirm", &me, r#"{"code": "000000"}"#).status, 422);
    let confirmed = post(&server, "/account/two-factor/confirm", &me, &format!(r#"{{"code": "{}"}}"#, kumi_rt::otp::totp(&secret, now_ms())));
    assert_eq!(confirmed.status, 200, "{confirmed:?}");
    let codes: Vec<String> = confirmed.body.split('"').filter(|p| p.len() == 19 && p.matches('-').count() == 3).map(str::to_string).collect();
    assert_eq!(codes.len(), 8, "{}", confirmed.body);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM two_factor_recovery WHERE length(code_hash) = 64"), 8);
    assert_eq!(
        // The whole code without its dashes: four of its characters turn up in some hash by chance.
        server.sql_int(&format!("SELECT COUNT(*) FROM two_factor_recovery WHERE code_hash LIKE '%{}%'", codes[0].replace('-', ""))),
        0,
        "a recovery code is stored as it is"
    );
    assert!(page(&server, "/account/two-factor", &me).body.contains("8 recovery codes"));

    // From now on the password alone signs nobody in.
    let owed = login();
    assert_eq!(owed.status, 200, "{owed:?}");
    assert!(owed.header("set-cookie").is_none() && owed.body.starts_with("{\"user_id\":0,\"challenge\":\""), "{owed:?}");
    let challenge = field(&owed.body, "challenge");
    assert_eq!(server.sql_text("SELECT token_hash FROM two_factor_challenges ORDER BY id DESC LIMIT 1"), kumi_rt::sha::sha256_hex(&challenge));
    let form = page(&server, &format!("/login/second?challenge={challenge}"), &[]);
    assert!(form.status == 200 && form.body.contains("name=\"code\"") && form.body.contains("5 tries left"), "{}", form.body);
    // A wrong code is counted and signs nobody in.
    let wrong = post(&server, "/login/second", &[], &format!(r#"{{"challenge": "{challenge}", "code": "000000"}}"#));
    assert!(wrong.status == 200 && wrong.body.contains("\"signed_in\":false") && wrong.header("set-cookie").is_none(), "{wrong:?}");
    assert!(page(&server, &format!("/login/second?challenge={challenge}"), &[]).body.contains("4 tries left"));
    // The code that turned the step on belongs to a step that is used up: it does not sign in.
    // A recovery code does, once.
    let by_recovery = post(&server, "/login/second", &[], &format!(r#"{{"challenge": "{challenge}", "code": "{}"}}"#, codes[0]));
    assert!(by_recovery.status == 200 && by_recovery.body.contains("\"signed_in\":true"), "{by_recovery:?}");
    let second_cookie = by_recovery.cookie();
    assert_eq!(server.request("GET", "/account", &[("accept", "application/json"), ("cookie", &second_cookie)], "").status, 200);
    // The finished sign-in cannot be finished again, and the used recovery code is used.
    let again = post(&server, "/login/second", &[], &format!(r#"{{"challenge": "{challenge}", "code": "{}"}}"#, codes[1]));
    assert_eq!(again.status, 404, "{again:?}");
    let challenge = field(&login().body, "challenge");
    let reused = post(&server, "/login/second", &[], &format!(r#"{{"challenge": "{challenge}", "code": "{}"}}"#, codes[0]));
    assert!(reused.body.contains("\"signed_in\":false"), "a recovery code worked twice: {reused:?}");
    // Five wrong codes end a sign-in, also for a right one.
    for _ in 0..4 {
        let _ = post(&server, "/login/second", &[], &format!(r#"{{"challenge": "{challenge}", "code": "111111"}}"#));
    }
    let over = post(&server, "/login/second", &[], &format!(r#"{{"challenge": "{challenge}", "code": "{}"}}"#, codes[1]));
    assert_eq!(over.status, 404, "a sign-in went on after five wrong codes: {over:?}");
    assert!(page(&server, &format!("/login/second?challenge={challenge}"), &[]).body.contains("Begin again"));
    // A browser's form post lands on the page that says what happened.
    let challenge = field(&login().body, "challenge");
    let posted = server.request(
        "POST",
        "/login/second",
        &[("accept", "text/html"), ("content-type", "application/x-www-form-urlencoded")],
        &format!("challenge={challenge}&code={}", codes[2]),
    );
    assert_eq!((posted.status, posted.header("location")), (303, Some("/login/second?challenge=")), "{posted:?}");
    let landed = page(&server, "/login/second?challenge=", &[("cookie", &posted.cookie())]);
    assert!(landed.body.contains("You are signed in") && landed.body.contains("url=/account"), "{}", landed.body);

    // Turning it off needs a code; afterwards the password signs in again.
    let me = [("cookie", second_cookie.as_str())];
    assert_eq!(post(&server, "/account/two-factor/disable", &me, r#"{"code": "000000"}"#).status, 422);
    assert_eq!(post(&server, "/account/two-factor/disable", &me, &format!(r#"{{"code": "{}"}}"#, codes[3])).status, 200);
    assert_eq!(server.sql_int("SELECT (SELECT COUNT(*) FROM two_factor) + (SELECT COUNT(*) FROM two_factor_recovery)"), 0);
    assert_eq!(login().body, "{\"user_id\":3,\"challenge\":\"\"}");
}

#[test]
fn two_factor_is_added_on_postgres() {
    add_and_test_on_postgres("third-2fa-pg", &["two-factor"], &[], |_| {});
}

// ---------------------------------------------------------------------------------------
// magic-link
// ---------------------------------------------------------------------------------------

/// The token of the newest mailed link to an address: what follows `marker` in the mail's text.
fn mailed_token(server: &Server, to: &str, marker: &str) -> String {
    let mail = server.sql_text(&format!("SELECT body FROM kumi_outbox WHERE to_addr = '{to}' AND body LIKE '%{marker}%' ORDER BY id DESC LIMIT 1"));
    mail.split(marker).nth(1).and_then(|rest| rest.split_whitespace().next()).unwrap_or_else(|| panic!("no link in: {mail}")).to_string()
}

#[test]
fn a_mailed_link_signs_in_once_and_only_when_its_button_is_pressed() {
    let dir = example("third-magic", "invoicing");
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let after = add_and_test(&dir, "magic-link", &[]);
    assert!(after >= before + 15, "{before} tests before, {after} with magic-link");
    let server = capkit::serve(&dir, "third-magic", &[]);

    // Asking: one answer for every address, one mail for a real one.
    let asked = post(&server, "/login/link", &[], r#"{"email": " Ada@Example.com "}"#);
    let nobody = post(&server, "/login/link", &[], r#"{"email": "nobody@example.com"}"#);
    assert_eq!((asked.status, asked.body.as_str()), (200, "{\"sent\":true}"), "{asked:?}");
    assert_eq!(asked.body, nobody.body);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM kumi_outbox"), 1);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM kumi_outbox WHERE to_addr = 'nobody@example.com'"), 0);
    // Asked again at once: the same answer, and no second mail to that mailbox.
    assert_eq!(post(&server, "/login/link", &[], r#"{"email": "ada@example.com"}"#).body, "{\"sent\":true}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM kumi_outbox"), 1, "one mailbox was mailed twice within a minute");

    let token = mailed_token(&server, "ada@example.com", "/login/link/open?token=");
    assert_eq!(server.sql_text("SELECT token_hash FROM magic_links"), kumi_rt::sha::sha256_hex(&token), "what is stored is the token's hash");
    // Looking at the link (a mail program does) signs nobody in and uses nothing up.
    let looked = page(&server, &format!("/login/link/open?token={token}"), &[]);
    assert!(looked.status == 200 && looked.body.contains("action=\"/login/link/open\"") && looked.header("set-cookie").is_none(), "{looked:?}");
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM magic_links WHERE used_ms IS NULL"), 1);
    // A wrong token is nothing; the stored hash is not the token.
    assert_eq!(post(&server, "/login/link/open", &[], r#"{"token": "ffffffffffffffffffffffffffffffff"}"#).status, 404);
    assert_eq!(post(&server, "/login/link/open", &[], &format!(r#"{{"token": "{}"}}"#, kumi_rt::sha::sha256_hex(&token))).status, 404);
    // The button signs in, once.
    let opened = post(&server, "/login/link/open", &[], &format!(r#"{{"token": "{token}"}}"#));
    assert_eq!((opened.status, opened.body.as_str()), (200, "{\"user_id\":1}"), "{opened:?}");
    let cookie = opened.cookie();
    assert_eq!(server.request("GET", "/invoices/1", &[("accept", "application/json"), ("cookie", &cookie)], "").status, 200);
    assert_eq!(post(&server, "/login/link/open", &[], &format!(r#"{{"token": "{token}"}}"#)).status, 404, "a link worked twice");
    assert!(page(&server, &format!("/login/link/open?token={token}"), &[]).body.contains("no longer good"));
    // The caller's address is limited: it does not get to ask for long.
    let limited = (0..12).any(|_| post(&server, "/login/link", &[], r#"{"email": "grace@example.com"}"#).status == 429);
    assert!(limited, "twelve requests in a row were all taken");
    assert!(server.sql_int("SELECT COUNT(*) FROM kumi_outbox WHERE to_addr = 'grace@example.com'") <= 1);
}

#[test]
fn magic_link_is_added_on_postgres() {
    add_and_test_on_postgres("third-magic-pg", &["magic-link"], &[], |_| {});
}

// ---------------------------------------------------------------------------------------
// search
// ---------------------------------------------------------------------------------------

const SEARCH_CUSTOMERS: [&str; 6] = ["--set", "table=customers", "--set", "field=name", "--set", "owner=owner_id"];

#[test]
fn search_finds_the_callers_rows_by_words_and_nobody_elses() {
    let dir = example("third-search", "invoicing");
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    // What it needs to be told, and what the screen says it brings.
    let (ok, out) = kumi(&dir, &["add", "search"]);
    assert!(!ok && out.contains("E058") && out.contains("--set table=") && out.contains("--set owner="), "{out}");
    let (ok, dry) = kumi(&dir, &["add", "search", "--dry-run", "--set", "table=customers", "--set", "field=name", "--set", "owner=owner_id"]);
    assert!(
        ok && dry.contains("search_customers/find  GET /search/customers")
            && dry.contains("tables it brings: customers_search")
            && !dry.contains("columns it edits"),
        "{dry}"
    );
    let after = add_and_test(&dir, "search", &SEARCH_CUSTOMERS);
    assert!(after >= before + 6, "{before} tests before, {after} with search");
    // The search query is answered by the index: nothing of it is let off the scan rule.
    let find = read(&dir, "scripts/search_customers/find/spec.toml");
    assert!(find.contains("MATCH :words") && !find.contains("allow_scan"), "{find}");

    // And the rule still holds for a full-text table that is read whole: asked without
    // MATCH, the same table is a scan, and `kumi check` says so.
    // (Read by itself, so that no plan can reach it row by row from the app's table.)
    let whole = find.replace(
        "SELECT t.id, t.name AS label FROM customers_search s JOIN customers t ON t.id = s.rowid WHERE customers_search MATCH :words AND t.owner_id = :owner ORDER BY s.rank LIMIT 20",
        "SELECT s.rowid AS id, s.name AS label FROM customers_search s WHERE :words != '' AND :owner > 0 ORDER BY s.rowid LIMIT 20",
    );
    assert_ne!(find, whole);
    write(&dir, "scripts/search_customers/find/spec.toml", &whole);
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("E106") && out.contains("reads every row of `customers_search`"), "{out}");
    write(&dir, "scripts/search_customers/find/spec.toml", &find);

    // "Found at once": the script that makes a customer queues the job.
    let spec = read(&dir, "scripts/customers/create/spec.toml");
    let wired = spec.replacen("write = [\"customers\"]\n", "write = [\"customers\"]\njobs = [\"search_customers/sync\"]\n", 1);
    assert_ne!(spec, wired, "the example's customers/create changed: adjust this test");
    write(&dir, "scripts/customers/create/spec.toml", &wired);
    let body = read(&dir, "scripts/customers/create/body.rs");
    let wired = body.replacen("    Ok(Output { id })", "    cx.jobs.search_customers_sync(0);\n    Ok(Output { id })", 1);
    assert_ne!(body, wired);
    write(&dir, "scripts/customers/create/body.rs", &wired);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    let server = capkit::serve(&dir, "third-search", &[]);
    let search = |who: (&str, &str), q: &str| server.request("GET", &format!("/search/customers?q={q}"), &[("accept", "text/html"), who], "");
    // Ada and Grace each make a customer; the job brings the index in step with all of them.
    assert_eq!(post(&server, "/customers", &[ADA], r#"{"name": "Zephyr Works & Sons", "email": "z@example.com"}"#).status, 200);
    assert_eq!(post(&server, "/customers", &[GRACE], r#"{"name": "Zephyr Imports", "email": "zi@example.com"}"#).status, 200);
    pgkit::eventually(
        "the index holds the new customers",
        30,
        || server.sql_int("SELECT COUNT(*) FROM customers_search WHERE customers_search MATCH 'zephyr'") == 2,
        String::new,
    );
    // Each finds her own, by a word and by the beginnings of words, and not the other's.
    let hers = search(ADA, "zephyr");
    assert!(hers.status == 200 && hers.body.contains("Zephyr Works &amp; Sons") && !hers.body.contains("Zephyr Imports"), "{}", hers.body);
    assert!(search(ADA, "wor+zep").body.contains("Zephyr Works"), "beginnings of words, in any order");
    let other = search(GRACE, "zephyr");
    assert!(other.body.contains("Zephyr Imports") && !other.body.contains("Zephyr Works"), "{}", other.body);
    // Customers that were there before the component: the job took them in too.
    assert!(search(ADA, "north").body.contains("Northwind"), "{}", search(ADA, "north").body);
    // Every word must be there.
    assert!(search(ADA, "zephyr+imports").body.contains("Nothing of yours holds those words."));
    // What a caller types is never a query language: none of these is an error.
    for q in ["%22", "%22unclosed", "*", "zephyr+AND", "(%20)", "a%3Ab", "-zephyr", "zephyr*+OR+imports", "%27%3B+DROP+TABLE+customers%3B--"] {
        let answer = search(ADA, q);
        assert_eq!(answer.status, 200, "{q}: {}", answer.body);
        assert!(!answer.body.contains("Zephyr Imports"), "{q} found someone else's row");
    }
    assert_eq!(server.request("GET", "/search/customers", &[("accept", "text/html")], "").status, 303, "a visitor is sent to sign in");
}

#[test]
fn search_is_answered_by_an_index_on_postgres() {
    let Some(pg) = Pg::start("third-search-pg") else { return };
    let dir = example("third-search-pg-app", "invoicing-pg");
    let mut args = vec!["add", "search"];
    args.extend_from_slice(&SEARCH_CUSTOMERS);
    let (ok, out) = pg.kumi(&dir, &args);
    assert!(ok && out.contains("kumi add: ok"), "{out}");
    let find = read(&dir, "scripts/search_customers/find/spec.toml");
    assert!(find.contains("to_tsquery('simple', :words)") && !find.contains("allow_scan"), "{find}");
    assert!(read(&dir, "schema.sql").contains("CREATE INDEX customers_search ON customers USING GIN"));
    // The examples the component could not write, with the example's own rows: a search that
    // finds the caller's row by the beginnings of two words, and not someone else's.
    let more = "\n[[example]]\nname = \"finds the caller's customer by beginnings of words, and nobody else's\"\nseed = \"INSERT INTO users (id, email, name) VALUES (7, 'a@example.com', 'A'), (8, 'b@example.com', 'B'); INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES (1, 7, 'Northwind Traders', 'n@example.com', 0), (2, 7, 'Southwind', 's@example.com', 0), (3, 8, 'Northwind of someone else', 'x@example.com', 0);\"\nactor = { id = 7 }\ninput = { q = \"tra nor\" }\nok = { hits = 1, searched = true }\nhtml_contains = [\"Northwind Traders\"]\nhtml_lacks = [\"someone else\", \"Southwind\"]\n";
    write(&dir, "scripts/search_customers/find/spec.toml", &(find + more));
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{out}");
}

// ---------------------------------------------------------------------------------------
// tags
// ---------------------------------------------------------------------------------------

#[test]
fn tags_are_their_users_own_on_a_page_of_the_app_by_the_readmes_recipe() {
    let dir = example("third-tags", "invoicing");
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let after = add_and_test(&dir, "tags", &[]);
    assert!(after >= before + 12, "{before} tests before, {after} with tags");
    // "Tags on your own page", done to the example's invoice page as the README says.
    let spec = read(&dir, "scripts/invoices/show/spec.toml");
    let wired = spec
        .replacen("\"attachments\"]", "\"attachments\", \"tags\"]", 1)
        .replacen("attachments = \"rows:attachments\"\n", "attachments = \"rows:attachments\"\ntags = \"rows:tags\"\n", 1)
        .replacen(
            "[query.lines]",
            "[query.tags]\nsql = \"SELECT subject_kind AS kind, subject_id AS id, name FROM tags WHERE user_id = :user_id AND subject_kind = 'invoice' AND subject_id = :id ORDER BY name\"\nargs = { user_id = \"int\", id = \"int\" }\nreturns = \"many\"\n\n[query.lines]",
            1,
        );
    assert!(
        wired.contains("\"attachments\", \"tags\"]") && wired.contains("tags = \"rows:tags\"") && wired.contains("[query.tags]"),
        "the example's invoice page changed: adjust this test\n{wired}"
    );
    write(&dir, "scripts/invoices/show/spec.toml", &wired);
    let body = read(&dir, "scripts/invoices/show/body.rs");
    let wired = body
        .replacen(
            "    let reminders = cx.db.reminders(input.id)?;\n",
            "    let reminders = cx.db.reminders(input.id)?;\n    let tags = cx.db.tags(cx.actor.id, input.id)?;\n",
            1,
        )
        .replacen("reminders, attachments, paid,", "reminders, attachments, tags, paid,", 1);
    assert!(wired.contains("cx.db.tags(") && wired.contains("attachments, tags, paid"), "{wired}");
    write(&dir, "scripts/invoices/show/body.rs", &wired);
    let view = read(&dir, "scripts/invoices/show/view.html")
        + "<p>{% for t in tags %}{% include \"tag.html\" with t %}{% end %}</p>\n<form method=\"post\" action=\"/tags\"><input type=\"hidden\" name=\"kind\" value=\"invoice\"><input type=\"hidden\" name=\"id\" value=\"{{ invoice.id }}\"><input name=\"name\" maxlength=\"40\" required><button>Tag</button></form>\n";
    write(&dir, "scripts/invoices/show/view.html", &view);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    let server = capkit::serve(&dir, "third-tags", &[]);
    // Ada tags her invoice; the tag is on its page, with the button that removes it.
    let tagged = post(&server, "/tags", &[ADA], r#"{"kind": "invoice", "id": 1, "name": "  Follow Up "}"#);
    assert_eq!((tagged.status, tagged.body.as_str()), (200, "{\"name\":\"follow up\"}"), "{tagged:?}");
    assert_eq!(post(&server, "/tags", &[ADA], r#"{"kind": "invoice", "id": 1, "name": "FOLLOW UP"}"#).status, 200);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM tags"), 1, "the same tag twice is one tag");
    let invoice = page(&server, "/invoices/1", &[ADA]);
    assert!(
        invoice.status == 200 && invoice.body.contains("<span class=\"tag\">follow up") && invoice.body.contains("action=\"/tags/remove\""),
        "{}",
        invoice.body
    );
    // From a form, a browser is sent back to the page it was on.
    let form = server.request(
        "POST",
        "/tags",
        &[("accept", "text/html"), ("content-type", "application/x-www-form-urlencoded"), ("referer", &format!("http://{}/invoices/1", server.addr)), ADA],
        "kind=invoice&id=1&name=urgent",
    );
    assert_eq!((form.status, form.header("location")), (303, Some("/invoices/1")), "{form:?}");
    // What is no tag is refused, and nothing a tag holds is markup.
    assert_eq!(post(&server, "/tags", &[ADA], r#"{"kind": "invoice", "id": 1, "name": "<b>x</b>"}"#).status, 422);
    // Tags are their user's own. Grace tags the same id with a word of hers (she may: it
    // shows her nothing of the invoice, which stays not hers to see), and each sees her own.
    assert_eq!(post(&server, "/tags", &[GRACE], r#"{"kind": "invoice", "id": 1, "name": "graces"}"#).status, 200);
    assert_eq!(page(&server, "/invoices/1", &[GRACE]).status, 404, "a tag opened someone else's invoice");
    let adas = page(&server, "/tags", &[ADA]);
    assert!(adas.body.contains("follow up") && adas.body.contains("urgent") && !adas.body.contains("graces"), "{}", adas.body);
    let graces = page(&server, "/tags?tag=follow+up", &[GRACE]);
    assert!(graces.body.contains("Nothing of yours carries") && !graces.body.contains("invoice 1"), "{}", graces.body);
    assert!(page(&server, "/tags?tag=Follow+Up", &[ADA]).body.contains("invoice 1"));
    assert!(!page(&server, "/invoices/1", &[ADA]).body.contains("graces"));
    // Removing: one's own only.
    let removed = post(&server, "/tags/remove", &[GRACE], r#"{"kind": "invoice", "id": 1, "name": "urgent"}"#);
    assert_eq!(removed.body, "{\"removed\":false}", "{removed:?}");
    assert_eq!(post(&server, "/tags/remove", &[ADA], r#"{"kind": "invoice", "id": 1, "name": "Urgent"}"#).body, "{\"removed\":true}");
    assert_eq!(server.sql_text("SELECT group_concat(name, ',') FROM (SELECT name FROM tags ORDER BY name)"), "follow up,graces");
}

#[test]
fn tags_are_added_on_postgres() {
    add_and_test_on_postgres("third-tags-pg", &["tags"], &[], |_| {});
}

// ---------------------------------------------------------------------------------------
// activity-feed
// ---------------------------------------------------------------------------------------

const ADMIN: (&str, &str) = ("x-kumi-actor", "3:admin");

#[test]
fn a_feed_shows_what_scripts_recorded_to_its_user_and_a_teams_feed_to_its_members() {
    let dir = example("third-activity", "invoicing");
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let after = add_and_test(&dir, "activity-feed", &[]);
    assert!(after >= before + 10, "{before} tests before, {after} with activity-feed");
    add_and_test(&dir, "teams", &[]);

    // "Recording from a script", done to the example's script that makes a customer.
    let spec = read(&dir, "scripts/customers/create/spec.toml");
    let wired = spec.replacen("write = [\"customers\"]\n", "write = [\"customers\", \"activity\"]\n", 1).replacen(
        "[[example]]",
        "[query.record]\nsql = \"INSERT INTO activity (audience_kind, audience_id, actor_id, verb, summary, link, created_ms) VALUES (:audience, :audience_id, :actor_id, :verb, :summary, :link, :now)\"\nargs = { audience = \"text\", audience_id = \"int\", actor_id = \"int?\", verb = \"text\", summary = \"text\", link = \"text\", now = \"int\" }\nreturns = \"exec\"\n\n[[example]]",
        1,
    );
    assert!(
        wired.contains("\"customers\", \"activity\"]") && wired.contains("[query.record]"),
        "the example's customers/create changed: adjust this test\n{wired}"
    );
    write(&dir, "scripts/customers/create/spec.toml", &wired);
    let body = read(&dir, "scripts/customers/create/body.rs");
    let wired = body.replacen(
        "    Ok(Output { id })",
        "    cx.db.record(\"user\", cx.actor.id, Some(cx.actor.id), \"customer.created\", &format!(\"You added the customer {}\", input.name), \"/customers\", cx.now)?;\n    Ok(Output { id })",
        1,
    );
    assert_ne!(body, wired);
    write(&dir, "scripts/customers/create/body.rs", &wired);
    // "A team's feed", with the teams component's own membership query.
    let spec = read(&dir, "scripts/activity/team/spec.toml");
    let wired = spec.replacen("read = [\"activity\"]", "read = [\"activity\", \"team_members\"]", 1).replacen(
        "[[example]]",
        "[query.me]\nsql = \"SELECT role FROM team_members WHERE team_id = :team_id AND user_id = :user_id\"\nargs = { team_id = \"int\", user_id = \"int\" }\nreturns = \"one?\"\n\n[[example]]",
        1,
    );
    assert!(wired.contains("\"team_members\"]") && wired.contains("[query.me]"), "{wired}");
    write(&dir, "scripts/activity/team/spec.toml", &wired);
    let body = read(&dir, "scripts/activity/team/body.rs");
    let wired = body.replacen("    let _ = (cx.actor.id, team_id);\n    Ok(false)", "    Ok(cx.db.me(team_id, cx.actor.id)?.is_some())", 1);
    assert_ne!(body, wired, "member of activity/team changed: adjust this test");
    write(&dir, "scripts/activity/team/body.rs", &wired);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    let server = capkit::serve(&dir, "third-activity", &[]);
    // What Ada's script did shows in her feed, live, and in nobody else's.
    assert_eq!(post(&server, "/customers", &[ADA], r#"{"name": "Zephyr <Works>", "email": "z@example.com"}"#).status, 200);
    let hers = page(&server, "/activity", &[ADA]);
    assert!(
        hers.status == 200
            && hers.body.contains("You added the customer Zephyr &lt;Works&gt;")
            && hers.body.contains("href=\"/customers\"")
            && hers.body.contains("data-live"),
        "{}",
        hers.body
    );
    assert!(!page(&server, "/activity", &[GRACE]).body.contains("Zephyr"));
    // Recording by hand: an admin may, a user may not; a link leads into the app only.
    assert_eq!(post(&server, "/activity", &[GRACE], r#"{"audience": "user", "audience_id": 1, "verb": "x", "summary": "From Grace"}"#).status, 403);
    assert_eq!(
        post(&server, "/activity", &[ADMIN], r#"{"audience": "user", "audience_id": 2, "verb": "x", "summary": "See this", "link": "//elsewhere.example"}"#)
            .status,
        422
    );
    assert_eq!(post(&server, "/activity", &[ADMIN], r#"{"audience": "user", "audience_id": 2, "verb": "note", "summary": "Welcome, Grace"}"#).status, 200);
    assert!(page(&server, "/activity", &[GRACE]).body.contains("Welcome, Grace"));
    assert!(!page(&server, "/activity", &[ADA]).body.contains("Welcome, Grace"));

    // A team: Ada makes one. Its feed is for its members; its number is not a way in, and
    // an entry for team 1 is not in the feed of user 1.
    let team = post(&server, "/teams", &[ADA], r#"{"name": "Billing"}"#);
    assert_eq!(team.status, 200, "{team:?}");
    let team_id = server.sql_int("SELECT id FROM teams WHERE name = 'Billing'");
    assert_eq!(
        post(
            &server,
            "/activity",
            &[ADMIN],
            &format!(r#"{{"audience": "team", "audience_id": {team_id}, "verb": "plan", "summary": "The team moved to the yearly plan"}}"#)
        )
        .status,
        200
    );
    let feed = page(&server, &format!("/activity/team/{team_id}"), &[ADA]);
    assert!(feed.status == 200 && feed.body.contains("The team moved to the yearly plan"), "{}", feed.body);
    assert_eq!(page(&server, &format!("/activity/team/{team_id}"), &[GRACE]).status, 403, "someone who is not in the team read its feed");
    assert!(!page(&server, "/activity", &[ADA]).body.contains("yearly plan"), "a team's entry showed in a user's feed");
    assert!(!page(&server, "/activity", &[GRACE]).body.contains("yearly plan"));
}

#[test]
fn activity_feed_is_added_on_postgres() {
    add_and_test_on_postgres("third-activity-pg", &["activity-feed"], &[], |_| {});
}

// ---------------------------------------------------------------------------------------
// csv-export
// ---------------------------------------------------------------------------------------

const EXPORT_CUSTOMERS: [&str; 4] = ["--set", "table=customers", "--set", "owner=owner_id"];

/// The example the README asks the adopter to write, for the example app's customers: a
/// comma and quotes in one cell, a formula in another, and what the file must contain.
const EXPORT_EXAMPLE: &str = "\n[[example]]\nname = \"a comma and quotes are quoted, a formula is made text, and someone else's row is not there\"\nseed = \"INSERT INTO users (id, email, name) VALUES (7, 'a@example.com', 'A'), (8, 'b@example.com', 'B'); INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES (1, 7, 'Smith, \\\"Bob\\\" & Co', '=cmd@example.com', 5), (2, 8, 'Someone else', 'x@example.com', 5);\"\nactor = { id = 7 }\ninput = {}\nok = {}\nfile_name = \"customers.csv\"\nfile_type = \"text/csv\"\nfile_text_contains = [\"id,owner_id,name,email,created_ms\\r\\n1,7,\\\"Smith, \\\"\\\"Bob\\\"\\\" & Co\\\",'=cmd@example.com,5\\r\\n\"]\nfile_bytes = 85\n";

#[test]
fn a_table_is_exported_as_one_csv_file_that_a_spreadsheet_can_open_safely() {
    let dir = example("third-csv", "invoicing");
    let (ok, out) = kumi(&dir, &["add", "csv-export"]);
    assert!(!ok && out.contains("E058") && out.contains("--set table=") && out.contains("--set owner="), "{out}");
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let after = add_and_test(&dir, "csv-export", &EXPORT_CUSTOMERS);
    assert!(after >= before + 3, "{before} tests before, {after} with csv-export");
    // The script answers a file, and brings no page and no script for the browser.
    let spec = read(&dir, "scripts/export_customers/rows/spec.toml");
    assert!(spec.contains("route = \"GET /export/customers.csv\"") && spec.contains("file = { types = [\"text/csv\"], max_bytes = 20000000 }"), "{spec}");
    assert!(!dir.join("scripts/export_customers/rows/view.html").exists() && !dir.join("static/export_customers.js").exists());
    // The adopter's example, and a file of three rows at most ("keep the two together").
    write(&dir, "scripts/export_customers/rows/spec.toml", &(spec.clone() + EXPORT_EXAMPLE));
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    let server = capkit::serve(&dir, "third-csv", &[]);
    // Grace gets customers whose names are everything a CSV cell and a spreadsheet can trip over.
    let names = [
        r#"Plain"#,
        r#"Comma, Inc"#,
        r#"Says \"hi\""#,
        r#"Two\nlines"#,
        r#"=HYPERLINK(\"http://evil.example\",\"x\")"#,
        r#"+4912345"#,
        r#"-5"#,
        r#"-5+cmd|' /C calc'!A0"#,
        r#"@SUM(1+1)"#,
        r#" spaced "#,
    ];
    for name in names {
        let made = post(&server, "/customers", &[GRACE], &format!(r#"{{"name": "{name}", "email": "c@example.com"}}"#));
        assert_eq!(made.status, 200, "{name}: {made:?}");
    }
    // One request, and the answer is the file: a download, as CSV, with the mark Excel reads.
    let answer = server.request("GET", "/export/customers.csv", &[GRACE], "");
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.header("content-type"), Some("text/csv; charset=utf-8"), "{}", answer.head);
    assert_eq!(answer.header("content-disposition"), Some("attachment; filename=\"customers.csv\"; filename*=UTF-8''customers.csv"), "{}", answer.head);
    let file = answer.body.strip_prefix('\u{feff}').unwrap_or_else(|| panic!("no byte-order mark in front:\n{}", answer.body)).to_string();
    let lines: Vec<&str> = file.split("\r\n").collect();
    assert_eq!(lines[0], "id,owner_id,name,email,created_ms", "{file}");
    assert_eq!(file.matches("id,owner_id").count(), 1, "the column names are there once:\n{file}");
    // Each name as the file must hold it: quoted where CSV asks for it, and no cell a formula.
    for cell in [
        ",Plain,",
        ",\"Comma, Inc\",",
        ",\"Says \"\"hi\"\"\",",
        ",\"Two\nlines\",",
        ",\"'=HYPERLINK(\"\"http://evil.example\"\",\"\"x\"\")\",",
        ",'+4912345,",
        ",-5,",
        ",'-5+cmd|' /C calc'!A0,",
        ",'@SUM(1+1),",
    ] {
        assert!(file.contains(cell), "missing {cell:?} in:\n{file}");
    }
    // No cell of the file begins with what a spreadsheet runs (a plain negative number aside).
    for line in lines.iter().skip(1) {
        for cell in line.split(',') {
            let cell = cell.trim_start_matches('"');
            assert!(!cell.starts_with(['=', '+', '@']) && (!cell.starts_with('-') || cell[1..].chars().all(|c| c.is_ascii_digit())), "a formula in {line:?}");
        }
    }
    // Grace's rows, all of them and nobody else's: Ada's customers are not in her file.
    assert!(!file.contains("Northwind"), "{file}");
    let adas = server.request("GET", "/export/customers.csv", &[ADA], "");
    assert!(adas.body.contains("Northwind") && !adas.body.contains("Comma, Inc"), "{}", adas.body);
    // A visitor is sent to sign in; a program that is not signed in is told so. The old
    // address, the page with the button, is gone, and so is the script it loaded.
    assert_eq!(server.request("GET", "/export/customers.csv", &[("accept", "text/html")], "").status, 303);
    assert_eq!(server.request("GET", "/export/customers.csv", &[("accept", "application/json")], "").status, 401);
    assert_eq!(server.request("GET", "/export/customers", &[GRACE], "").status, 404);
    assert_eq!(server.request("GET", "/static/export_customers.js", &[], "").status, 404);
    drop(server);

    // A table with more rows than one file holds: the caller is told, and gets no file. (The
    // bound is lowered here as the README says to change it: ROWS and the LIMIT together.)
    write(&dir, "scripts/export_customers/rows/spec.toml", &spec.replace("LIMIT 50001", "LIMIT 2"));
    let body = read(&dir, "scripts/export_customers/rows/body.rs");
    let small = body.replacen("const ROWS: usize = 50000;", "const ROWS: usize = 1;", 1);
    assert_ne!(body, small);
    write(&dir, "scripts/export_customers/rows/body.rs", &small);
    let server = capkit::serve(&dir, "third-csv-small", &[]);
    for name in ["a", "b"] {
        assert_eq!(post(&server, "/customers", &[GRACE], &format!(r#"{{"name": "{name}", "email": "c@example.com"}}"#)).status, 200);
    }
    let refused = server.request("GET", "/export/customers.csv", &[GRACE, ("accept", "application/json")], "");
    assert!(refused.status == 422 && refused.body.contains("more than 1 rows") && refused.header("content-disposition").is_none(), "{refused:?}");
}

#[test]
fn csv_export_is_added_on_postgres() {
    let Some(pg) = Pg::start("third-csv-pg") else { return };
    let dir = example("third-csv-pg-app", "invoicing-pg");
    let mut args = vec!["add", "csv-export"];
    args.extend_from_slice(&EXPORT_CUSTOMERS);
    let (ok, out) = pg.kumi(&dir, &args);
    assert!(ok && out.contains("kumi add: ok"), "{out}");
    let spec = read(&dir, "scripts/export_customers/rows/spec.toml");
    write(&dir, "scripts/export_customers/rows/spec.toml", &(spec + EXPORT_EXAMPLE));
    let (ok, out) = pg.kumi(&dir, &["test"]);
    assert!(ok, "{out}");
}

// ---------------------------------------------------------------------------------------
// attachments
// ---------------------------------------------------------------------------------------

/// "Decide who may attach to what", for the kind `invoice`: the query and the arm, in `script`.
fn let_owners_of_invoices_in(dir: &Path, script: &str, effects_from: &str, effects_to: &str) {
    let spec = read(dir, &format!("scripts/{script}/spec.toml"));
    let wired = spec.replacen(effects_from, effects_to, 1).replacen(
        "[[example]]",
        "[query.my_invoice]\nsql = \"SELECT id FROM invoices WHERE id = :id AND owner_id = :owner_id\"\nargs = { id = \"int\", owner_id = \"int\" }\nreturns = \"one?\"\n\n[[example]]",
        1,
    );
    assert!(wired.contains(effects_to) && wired.contains("[query.my_invoice]"), "{script} changed: adjust this test\n{wired}");
    write(dir, &format!("scripts/{script}/spec.toml"), &wired);
    let body = read(dir, &format!("scripts/{script}/body.rs"));
    let wired = body.replace("    match kind {\n", "    match kind {\n        \"invoice\" => Ok(cx.db.my_invoice(id, cx.actor.id)?.is_some()),\n");
    assert_ne!(body, wired, "may_see of {script} changed: adjust this test");
    write(dir, &format!("scripts/{script}/body.rs"), &wired);
}

#[test]
fn a_file_is_attached_to_a_row_and_opened_by_those_who_may_see_the_row() {
    let dir = example("third-attachments", "invoicing");
    let before = {
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok, "{out}");
        tests_passed(&out)
    };
    let after = add_and_test(&dir, "attachments", &[]);
    assert!(after >= before + 9, "{before} tests before, {after} with attachments");
    let_owners_of_invoices_in(&dir, "attached/add", "write = [\"attached_files\"]", "read = [\"invoices\"]\nwrite = [\"attached_files\"]");
    let_owners_of_invoices_in(&dir, "attached/list", "read = [\"attached_files\"]", "read = [\"attached_files\", \"invoices\"]");
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    let server = capkit::serve(&dir, "third-attachments", &[]);
    let text = "paid in full, 4 December\n";
    let upload = |who: (&str, &str), kind: &str, id: i64, name: &str, kind_of_file: &str, bytes: &[u8]| {
        post(
            &server,
            "/attachments",
            &[who],
            &format!(
                r#"{{"kind": "{kind}", "id": {id}, "doc": {{"name": "{name}", "type": "{kind_of_file}", "base64": "{}"}}}}"#,
                kumi_rt::files::base64_encode(bytes)
            ),
        )
    };
    // An id is a claim, not a right: Grace attaches nothing to Ada's invoice and sees none of
    // its files; nobody attaches to a kind the app has not wired; and nothing was kept.
    assert_eq!(upload(GRACE, "invoice", 1, "note.txt", "text/plain", text.as_bytes()).status, 403);
    assert_eq!(upload(ADA, "customer", 1, "note.txt", "text/plain", text.as_bytes()).status, 403);
    assert_eq!(page(&server, "/attachments/invoice/1", &[GRACE]).status, 403);
    assert_eq!(server.sql_int("SELECT (SELECT COUNT(*) FROM attached_files) + (SELECT COUNT(*) FROM kumi_files)"), 0);
    // What the bytes are decides, not what the sender calls them.
    assert_eq!(upload(ADA, "invoice", 1, "receipt.pdf", "application/pdf", b"<html><script>alert(1)</script></html>").status, 422);
    assert_eq!(upload(ADA, "invoice", 1, "tool.exe", "application/octet-stream", b"MZ\x90\x00").status, 422);
    // Ada attaches a note to her invoice.
    let made = upload(ADA, "invoice", 1, "note <1>.txt", "text/plain", text.as_bytes());
    assert_eq!(made.status, 200, "{made:?}");
    assert_eq!(server.sql_text("SELECT name || ' ' || size || ' ' || content_type FROM attached_files"), format!("note <1>.txt {} text/plain", text.len()));
    // Its page lists the file with a signed address, and the address gives the bytes back.
    let list = page(&server, "/attachments/invoice/1", &[ADA]);
    assert!(
        list.status == 200 && list.body.contains("note &lt;1&gt;.txt") && list.body.contains("/attachments/1/remove") && list.body.contains("data-live"),
        "{}",
        list.body
    );
    let address = list
        .body
        .split("href=\"")
        .find(|part| part.starts_with("/_kumi/files/"))
        .and_then(|part| part.split('"').next())
        .unwrap_or_else(|| panic!("{}", list.body))
        .replace("&amp;", "&");
    let file = server.request("GET", &address, &[], "");
    assert_eq!((file.status, file.bytes.as_slice()), (200, text.as_bytes()), "{file:?}");
    // The address without its signature opens nothing.
    assert_ne!(server.request("GET", address.split('?').next().unwrap(), &[], "").status, 200);
    // Removing: whoever attached it. The row goes, and kumi lets the file go.
    assert_eq!(post(&server, "/attachments/1/remove", &[GRACE], "{}").status, 404);
    assert_eq!(post(&server, "/attachments/1/remove", &[ADA], "{}").status, 200);
    assert_eq!(server.sql_int("SELECT (SELECT COUNT(*) FROM attached_files) + (SELECT COUNT(*) FROM kumi_files)"), 0);
    assert!(page(&server, "/attachments/invoice/1", &[ADA]).body.contains("No files yet."));
}

#[test]
fn attachments_are_added_on_postgres() {
    add_and_test_on_postgres("third-attachments-pg", &["attachments"], &[], |_| {});
}

// ---------------------------------------------------------------------------------------
// avatars
// ---------------------------------------------------------------------------------------

/// A PNG of one pixel.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

#[test]
fn a_user_sets_a_picture_and_the_account_page_shows_it_by_the_readmes_recipe() {
    let dir = plain("third-avatars");
    add_and_test(&dir, "accounts", &[]);
    add_and_test(&dir, "avatars", &[]);
    // "A picture on your own page", done to the accounts component's account page.
    let spec = read(&dir, "scripts/accounts/account/spec.toml");
    let wired = spec.replacen("read = [\"users\"]", "read = [\"users\", \"avatars\"]", 1).replacen(
        "SELECT email, name, role, verified_ms, created_ms FROM users WHERE id = :id",
        "SELECT u.email, u.name, u.role, u.verified_ms, u.created_ms, a.file AS picture FROM users u LEFT JOIN avatars a ON a.user_id = u.id WHERE u.id = :id",
        1,
    );
    assert!(wired.contains("\"avatars\"]") && wired.contains("a.file AS picture"), "accounts/account changed: adjust this test\n{wired}");
    write(&dir, "scripts/accounts/account/spec.toml", &wired);
    let view = read(&dir, "scripts/accounts/account/view.html");
    write(&dir, "scripts/accounts/account/view.html", &format!("{{% if user.picture %}}{{% include \"avatar.html\" with user.picture %}}{{% end %}}\n{view}"));
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");

    let server = capkit::serve(&dir, "third-avatars", &[]);
    let made = post(&server, "/signup", &[], r#"{"email": "lin@example.com", "name": "Lin", "password": "correct horse battery"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let cookie = made.cookie();
    let me = [("cookie", cookie.as_str())];
    assert!(!page(&server, "/account", &me).body.contains("<img"), "a picture before one was set");
    // What is only called a picture is not taken, and an SVG is not a picture here.
    let svg = kumi_rt::files::base64_encode(b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"/>");
    assert_eq!(post(&server, "/account/avatar", &me, &format!(r#"{{"picture": {{"name": "me.png", "type": "image/png", "base64": "{svg}"}}}}"#)).status, 422);
    assert_eq!(
        post(&server, "/account/avatar", &me, &format!(r#"{{"picture": {{"name": "me.svg", "type": "image/svg+xml", "base64": "{svg}"}}}}"#)).status,
        422
    );
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM kumi_files"), 0);
    // A picture: on the account page as an image with a signed address, which gives the bytes.
    let set = post(&server, "/account/avatar", &me, &format!(r#"{{"picture": {{"name": "me.png", "base64": "{PNG}"}}}}"#));
    assert_eq!(set.status, 200, "{set:?}");
    let account = page(&server, "/account", &me);
    let address = account
        .body
        .split("<img class=\"avatar\" src=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("{}", account.body))
        .replace("&amp;", "&");
    assert!(address.starts_with("/_kumi/files/"), "{address}");
    let picture = server.request("GET", &address, &[], "");
    assert_eq!(picture.status, 200, "{picture:?}");
    assert_eq!(picture.bytes, kumi_rt::files::base64_decode(PNG).unwrap());
    assert!(picture.head.to_ascii_lowercase().contains("content-type: image/png"), "{}", picture.head);
    // Another takes its place: one row, and kumi holds one file for it, not two.
    let gif = kumi_rt::files::base64_encode(
        b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;",
    );
    assert_eq!(post(&server, "/account/avatar", &me, &format!(r#"{{"picture": {{"name": "me.gif", "base64": "{gif}"}}}}"#)).status, 200);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM avatars"), 1);
    assert_eq!(server.sql_text("SELECT group_concat(type, ',') FROM kumi_files"), "image/gif", "the picture before was not let go");
    // Removed: no picture on the page, and nothing kept.
    assert_eq!(post(&server, "/account/avatar/remove", &me, "{}").body, "{\"removed\":true}");
    assert!(!page(&server, "/account", &me).body.contains("<img"));
    assert_eq!(server.sql_int("SELECT (SELECT COUNT(*) FROM avatars) + (SELECT COUNT(*) FROM kumi_files)"), 0);
    // Nobody sets a picture without being signed in.
    assert_eq!(post(&server, "/account/avatar", &[], &format!(r#"{{"picture": {{"name": "me.png", "base64": "{PNG}"}}}}"#)).status, 401);
}

#[test]
fn avatars_are_added_on_postgres() {
    add_and_test_on_postgres("third-avatars-pg", &["avatars"], &[], |_| {});
}
