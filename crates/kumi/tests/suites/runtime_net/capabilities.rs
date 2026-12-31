//! The capabilities a script turns on under `[effects]` beyond the core: what `kumi check`
//! says about each, what `kumi show` prints, and the example app using them over HTTP.
//! (Shared helpers are in `capkit/`.)
use crate::capkit;
use capkit::*;

const PAGE: &str = r#"kind = "page"
route = "GET /notes"
actor = "user"

[input]

[output]
n = "int"

[effects]
read = ["notes"]
password = true

[query.count]
sql = "SELECT COUNT(*) FROM notes WHERE owner_id = :owner_id"
args = { owner_id = "int" }
returns = "scalar:int"
allow_scan = true

[[example]]
name = "renders"
input = {}
ok = { n = 0 }
"#;

#[test]
fn a_page_may_not_declare_the_password_effect() {
    let dir = app(
        "pw-page",
        &[
            ("scripts/notes/list/spec.toml", PAGE),
            (
                "scripts/notes/list/body.rs",
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { n: cx.db.count(cx.actor.id)? })\n}\n",
            ),
            ("scripts/notes/list/view.html", "<p>{{ n }}</p>\n"),
        ],
    );
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("error[E040]") && out.contains("scripts/notes/list/spec.toml"), "{out}");
    assert!(out.contains("fix: take the password in an action"), "{out}");
}

const SET: &str = r#"kind = "action"
route = "POST /secret"
actor = "user"

[input]
secret = { type = "text", min = 1, max = 100, secret = true }

[output]
same = "bool"

[effects]
write = ["notes"]
EFFECT

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[query.stored]
sql = "SELECT body FROM notes WHERE id = :id"
args = { id = "int" }
returns = "scalar:text"

[[example]]
name = "stores a hash that verifies"
input = { secret = "hunter2 hunter2" }
ok = { same = true }
db = [
  { sql = "SELECT COUNT(*) FROM notes WHERE body LIKE '$scrypt$ln=4,r=8,p=1$%'", is = 1 },
  { sql = "SELECT COUNT(*) FROM notes WHERE body LIKE '%hunter2%'", is = 0 },
]
"#;

const SET_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let hash = cx.password.hash(&input.secret);
    let id = cx.db.insert(cx.actor.id, &hash)?;
    let stored = cx.db.stored(id)?;
    let same = cx.password.verify(&input.secret, &stored) && !cx.password.verify(\"another\", &stored) && !cx.password.outdated(&stored);
    Ok(Output { same })
}
";

#[test]
fn a_script_that_declares_it_hashes_and_verifies_and_show_lists_the_methods() {
    let dir = app("pw-ok", &[("scripts/notes/secret/spec.toml", &SET.replace("EFFECT", "password = true")), ("scripts/notes/secret/body.rs", SET_BODY)]);
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    // The same test twice gives the same stored string: the salt comes from the call's seed.
    let (ok, out) = kumi(&dir, &["test", "--fresh"]);
    assert!(ok && out.contains("2 tests passed"), "{out}");
    let (ok, out) = kumi(&dir, &["show", "notes/secret"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "{out}");
    for line in [
        "cx.password.hash(password: &str) -> String",
        "cx.password.verify(password: &str, hash: &str) -> bool",
        "cx.password.verify_absent(password: &str) -> bool",
        "cx.password.outdated(hash: &str) -> bool",
    ] {
        assert!(out.contains(line), "`kumi show` does not print {line:?}:\n{out}");
    }
}

#[test]
fn a_script_that_does_not_declare_it_has_no_cx_password() {
    let dir = app("pw-undeclared", &[("scripts/notes/secret/spec.toml", &SET.replace("EFFECT", "")), ("scripts/notes/secret/body.rs", SET_BODY)]);
    let (ok, out) = kumi(&dir, &["check"]);
    let (_, shown) = kumi(&dir, &["show", "notes/secret"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("no field `password`"), "{out}");
    assert!(!shown.contains("cx.password"), "{shown}");
}

#[test]
fn the_password_command_prints_what_the_runtime_verifies() {
    let run = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_kumi")).args(args).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    // For a seed file: the cost tests use, and the same line every time.
    let (ok, fast) = run(&["password", "invoicing-demo"]);
    assert!(ok && fast.starts_with("$scrypt$ln=4,r=8,p=1$"), "{fast}");
    assert_eq!(run(&["password", "invoicing-demo"]).1, fast);
    assert!(kumi_rt::password::verify("invoicing-demo", &fast) && !kumi_rt::password::verify("invoicing-dem0", &fast));
    // The example's seed holds exactly this line.
    let seed = std::fs::read_to_string(repo().join("examples/invoicing/seed.sql")).unwrap();
    assert!(seed.contains(&fast), "examples/invoicing/seed.sql does not hold the hash of its documented password");
    // For a real password: the server's cost and a salt of its own.
    let (ok, full) = run(&["password", "--release", "invoicing-demo"]);
    assert!(ok && full.starts_with("$scrypt$ln=15,r=8,p=1$"), "{full}");
    assert_ne!(run(&["password", "--release", "invoicing-demo"]).1, full);
    assert!(kumi_rt::password::verify("invoicing-demo", &full));
    assert!(!run(&["password"]).0);
}

#[test]
fn sign_up_sign_in_and_change_password_over_http() {
    let s = serve_example("passwords", &[]);
    let sent = |path: &str, cookie: &str, body: &str| s.request("POST", path, &[JSON, ("cookie", cookie)], body);
    // The seeded demo account signs in with its documented password, and with no other.
    let r = sent("/login", "", r#"{"email":"ada@example.com","password":"invoicing-demo"}"#);
    assert!(r.status == 200 && r.head.contains("set-cookie: kumi_session="), "{r:?}");
    let r = sent("/login", "", r#"{"email":"ada@example.com","password":"invoicing-demO"}"#);
    assert!(r.status == 422 && r.body.contains("\"wrong_login\"") && !r.head.contains("set-cookie"), "{r:?}");
    let r = sent("/login", "", r#"{"email":"ada@example.com"}"#);
    assert_eq!(r.status, 422, "{r:?}");

    // A new account: the stored value is a hash at the server's cost, never the password.
    let r = sent("/signup", "", r#"{"email":"lin@example.com","name":"Lin","password":"correct horse battery"}"#);
    assert!(r.status == 200, "{r:?}");
    let cookie = r.cookie();
    let stored = s.sql_text("SELECT password_hash FROM users WHERE email = 'lin@example.com'");
    assert!(stored.starts_with("$scrypt$ln=15,r=8,p=1$") && !stored.contains("correct"), "{stored}");
    assert!(kumi_rt::password::verify("correct horse battery", &stored));
    let r = sent("/signup", "", r#"{"email":"lin@example.com","name":"Lin","password":"correct horse battery"}"#);
    assert!(r.status == 409 && r.body.contains("\"email_taken\""), "{r:?}");
    let r = sent("/signup", "", r#"{"email":"short@example.com","name":"S","password":"short"}"#);
    assert_eq!(r.status, 422, "{r:?}");

    // "No such account" and "wrong password" give the same answer, and both do the work of
    // a check: neither comes back before a hash at the server's cost could have been made.
    let floor = std::time::Duration::from_millis(15);
    let t = std::time::Instant::now();
    let unknown = sent("/login", "", r#"{"email":"nobody@example.com","password":"correct horse battery"}"#);
    let unknown_took = t.elapsed();
    let t = std::time::Instant::now();
    let wrong = sent("/login", "", r#"{"email":"lin@example.com","password":"correct horse batterz"}"#);
    let wrong_took = t.elapsed();
    assert_eq!((unknown.status, &unknown.body), (wrong.status, &wrong.body));
    assert!(unknown.status == 422 && unknown.body.contains("Wrong email address or password."), "{unknown:?}");
    assert!(unknown_took >= floor && wrong_took >= floor, "unknown account: {unknown_took:?}, wrong password: {wrong_took:?}");

    // Changing the password needs the current one; afterwards only the new one signs in.
    let r = sent("/account/password", &cookie, r#"{"current":"not it","new":"an even better one"}"#);
    assert!(r.status == 422 && r.body.contains("\"wrong_password\""), "{r:?}");
    let r = sent("/account/password", &cookie, r#"{"current":"correct horse battery","new":"an even better one"}"#);
    assert!(r.status == 200 && r.body.contains("\"changed\":true"), "{r:?}");
    assert_eq!(sent("/login", "", r#"{"email":"lin@example.com","password":"correct horse battery"}"#).status, 422);
    assert_eq!(sent("/login", "", r#"{"email":"lin@example.com","password":"an even better one"}"#).status, 200);
    assert_eq!(sent("/account/password", "", r#"{"current":"x","new":"an even better one"}"#).status, 401);
    // The account page carries the form.
    let page = s.request("GET", "/account", &[("cookie", &cookie), ("accept", "text/html")], "");
    assert!(page.status == 200 && page.body.contains("action=\"/account/password\"") && page.body.contains("lin@example.com"), "{page:?}");
}

#[test]
fn a_password_cost_the_server_does_not_know_stops_the_start() {
    let out = start_example_expecting_failure("password-cost", &[("KUMI_PASSWORD_COST", "9000")]);
    assert!(out.contains("KUMI_PASSWORD_COST=9000") && out.contains("from 10 to 20"), "{out}");
}
