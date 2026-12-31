//! What a first user's hour left to do, second round: the accounts a development database
//! starts with (and a deployed server never has), a layout that shows each link to whom it
//! is for, a check that names the component's update where a script came from a component,
//! a panic that replays as the page the server sent, and a development database that keeps
//! its rows across a restart.
use crate::pgkit;
use pgkit::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// `kumi serve` as a developer runs it, with what it printed and where it listens. It is
/// stopped when this is dropped.
struct Served {
    child: std::process::Child,
    addr: String,
    out: PathBuf,
}

impl Served {
    fn start(dir: &Path, tag: &str, args: &[&str], env: &[(&str, &str)]) -> Served {
        let out = tmp(&format!("{tag}-serve.out"));
        let file = std::fs::File::options().create(true).append(true).open(&out).unwrap();
        let mut cmd = Command::new(kumi_bin());
        cmd.arg("serve").args(args).arg("--dir").arg(dir).env("KUMI_ADDR", "127.0.0.1:0").env_remove("KUMI_RECORD").stdin(Stdio::null());
        cmd.stdout(file.try_clone().unwrap()).stderr(file);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut served = Served { child: cmd.spawn().expect("start kumi serve"), addr: String::new(), out };
        let until = Instant::now() + Duration::from_secs(240);
        loop {
            let text = served.said();
            if let Some(line) = text.lines().find(|l| l.contains("listening on http://")) {
                served.addr = line.rsplit("http://").next().unwrap().trim().to_string();
                return served;
            }
            assert!(Instant::now() < until, "kumi serve did not listen:\n{text}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn said(&self) -> String {
        std::fs::read_to_string(&self.out).unwrap_or_default()
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The session cookie an answer set, as a `cookie` header's value.
fn cookie(head: &str) -> String {
    head.lines()
        .find_map(|l| l.to_ascii_lowercase().starts_with("set-cookie: ").then(|| l[12..].split(';').next().unwrap_or("").to_string()))
        .unwrap_or_else(|| panic!("no cookie in:\n{head}"))
}

fn sign_in(addr: &str, email: &str, password: &str) -> (u16, String, String) {
    request(addr, "POST", "/login", &[JSON, ("accept", "application/json")], &format!(r#"{{"email": "{email}", "password": "{password}"}}"#))
}

fn page(addr: &str, path: &str, cookie: &str) -> String {
    let (status, _, body) = request(addr, "GET", path, &[("accept", "text/html"), ("cookie", cookie)], "");
    assert_eq!(status, 200, "{path}: {body}");
    body
}

/// `kumi init <name> --with <list>` in a folder of the test's own; what it printed, and the app.
fn init(tag: &str, with: &str) -> (String, PathBuf) {
    let parent = tmp(tag);
    std::fs::create_dir_all(&parent).unwrap();
    let out = Command::new(kumi_bin()).current_dir(&parent).args(["init", "app", "--with", with]).output().expect("run kumi init");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("kumi init: ok"), "{said}");
    (said, parent.join("app"))
}

/// With `accounts`, a development database starts with two accounts whose password is said
/// where a first user looks. What other components seed belongs to them, so a new sign-up
/// is nobody's owner or member. The layout shows a visitor the way in and someone signed in
/// the way out, never both. And none of it is in the database of a server that is deployed.
#[test]
fn the_development_accounts_are_there_under_serve_and_never_on_a_server() {
    let (said, dir) = init("first-user-2-accounts", "accounts,teams");
    assert!(said.contains("sign in as ada@dev.example or grace@dev.example, password `kumi-demo`"), "{said}");
    let readme = std::fs::read_to_string(dir.join("components/accounts/README.md")).unwrap();
    assert!(readme.contains("ada@dev.example") && readme.contains("`kumi-demo`"), "the README does not say how to sign in");
    {
        let s = Served::start(&dir, "first-user-2-accounts", &[], &[]);
        // Ada is there, owns the example team, and Grace is its member.
        let (status, head, body) = sign_in(&s.addr, "ada@dev.example", "kumi-demo");
        assert_eq!(status, 200, "{body}");
        let ada = cookie(&head);
        assert!(page(&s.addr, "/teams", &ada).contains("Example team"));
        let (status, head, _) = sign_in(&s.addr, "grace@dev.example", "kumi-demo");
        assert_eq!(status, 200);
        assert!(page(&s.addr, "/teams", &cookie(&head)).contains("Example team"));
        // Someone who signs up is the third, and has no team.
        let new = r#"{"email": "lin@example.com", "name": "Lin", "password": "correct horse battery"}"#;
        let (status, head, body) = request(&s.addr, "POST", "/signup", &[JSON, ("accept", "application/json")], new);
        assert!(status == 200 && body.contains("\"user_id\":3"), "{status} {body}");
        let lin = cookie(&head);
        assert!(!page(&s.addr, "/teams", &lin).contains("Example team"), "a new account was given a team it never made");
        // The layout: a visitor sees the way in and nothing of an account; someone signed in
        // sees their pages and the way out, and no link to sign in or up.
        let out = page(&s.addr, "/", "");
        assert!(out.contains("href=\"/login\"") && out.contains("href=\"/signup\""), "{out}");
        assert!(!out.contains("href=\"/account\"") && !out.contains("action=\"/logout\"") && !out.contains("href=\"/teams\""), "{out}");
        let inside = page(&s.addr, "/", &lin);
        assert!(inside.contains("href=\"/account\"") && inside.contains("href=\"/teams\"") && inside.contains("action=\"/logout\""), "{inside}");
        assert!(!inside.contains("href=\"/login\"") && !inside.contains("href=\"/signup\""), "someone signed in is shown the way in:\n{inside}");
    }
    // The same app as a server runs it: built, started without the development settings, on
    // a database it creates. Nobody is in it, and the stated password opens nothing.
    let binary = build_plain(&dir);
    let db = tmp("first-user-2-accounts-prod.db");
    let out = tmp("first-user-2-accounts-prod.out");
    let file = std::fs::File::create(&out).unwrap();
    let mut cmd = Command::new(&binary);
    for gone in ["KUMI_DEV", "KUMI_SEED", "KUMI_DASHBOARD", "KUMI_MAIL", "KUMI_RECORD"] {
        cmd.env_remove(gone);
    }
    cmd.current_dir(&dir).env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db).env("KUMI_SECRET", "a-secret-of-this-test-0123456789abcdef0123456789");
    let child = cmd.stdin(Stdio::null()).stdout(file.try_clone().unwrap()).stderr(file).spawn().expect("start the app");
    let mut server = Served { child, addr: String::new(), out };
    eventually("the server listens", 60, || server.said().contains("listening on http://"), || server.said());
    server.addr = server.said().lines().find(|l| l.contains("listening on http://")).unwrap().rsplit("http://").next().unwrap().trim().to_string();
    let (status, _, body) = sign_in(&server.addr, "ada@dev.example", "kumi-demo");
    assert!(status == 422 && body.contains("wrong_login"), "a development account signs in on a server: {status} {body}");
    drop(server);
    let c = rusqlite::Connection::open(&db).unwrap();
    let count = |table: &str| c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!((count("users"), count("teams"), count("team_members")), (0, 0, 0), "seed rows reached a server's database");
}

/// An app made with an older kumi holds a component's scripts as they were, and a check
/// that came later (`E082`) finds them. The fix for such a script is the component's newer
/// version; the hand edit is said second. A script of the app's own gets the hand edit alone.
#[test]
fn a_check_that_a_components_script_fails_names_the_components_update() {
    let (_, dir) = init("first-user-2-e082", "accounts");
    // As an app that holds `accounts` 2: the password of the sign-in not marked, in the script
    // and in the reference copy it was copied from, and the lock at 2 with that file's checksum.
    let mut unmarked = String::new();
    for file in ["scripts/accounts/login/spec.toml", "components/accounts/scripts/accounts/login/spec.toml"] {
        let text = std::fs::read_to_string(dir.join(file)).unwrap();
        assert!(text.contains("password = { type = \"text\", max = 200, secret = true }"), "{text}");
        unmarked = text.replace("max = 200, secret = true }", "max = 200 }");
        std::fs::write(dir.join(file), &unmarked).unwrap();
    }
    let manifest = std::fs::read_to_string(dir.join("components/accounts/component.toml")).unwrap();
    std::fs::write(dir.join("components/accounts/component.toml"), manifest.replace("version = 5", "version = 2")).unwrap();
    let lock = std::fs::read_to_string(dir.join("components.lock")).unwrap();
    assert!(lock.contains("version = 5"), "{lock}");
    let sum = kumi_rt::sha::hex(&kumi_rt::sha::sha256(unmarked.as_bytes()));
    let lock: Vec<String> =
        lock.replace("version = 5", "version = 2")
            .lines()
            .map(|l| {
                if l.starts_with("\"scripts/accounts/login/spec.toml\" = ") {
                    format!("\"scripts/accounts/login/spec.toml\" = \"{sum}\"")
                } else {
                    l.to_string()
                }
            })
            .collect();
    std::fs::write(dir.join("components.lock"), lock.join("\n") + "\n").unwrap();
    let fix_of = |out: &str, file: &str| {
        let at = out.find(&format!("error[E082] {file}")).unwrap_or_else(|| panic!("no E082 for {file} in:\n{out}"));
        out[at..].lines().find(|l| l.trim_start().starts_with("fix:")).unwrap_or_else(|| panic!("no fix line for {file} in:\n{out}")).to_string()
    };
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok, "{out}");
    let theirs = fix_of(&out, "scripts/accounts/login/spec.toml");
    assert!(
        theirs.contains("this script came from the component `accounts` (version 2 here, 5 in this kumi")
            && theirs.contains("run `kumi component update accounts`")
            && theirs.find("kumi component update").unwrap() < theirs.find("secret = true").unwrap(),
        "{theirs}"
    );
    // The command it names does it: the newer version's script is taken, and the app passes.
    let (ok, out) = kumi(&dir, &["component", "update", "accounts"]);
    assert!(ok && out.contains("kumi component update: ok · `accounts` is at version 5"), "{out}");
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(ok, "{out}");
    // A script of the app's own with the same slip.
    script(
        &dir,
        "vault/open",
        "kind = \"action\"\nroute = \"POST /vault\"\nactor = \"user\"\n\n[input]\nphrase = { type = \"text\", max = 200 }\n\n[output]\nopen = \"bool\"\n\n[effects]\npassword = true\n\n[[example]]\nname = \"a wrong phrase opens nothing\"\ninput = { phrase = \"x\" }\nok = { open = false }\n",
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { open: cx.password.verify(&input.phrase, \"not a hash\") })\n}\n",
    );
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok, "{out}");
    let own = fix_of(&out, "scripts/vault/open/spec.toml");
    assert!(own.contains("add secret = true to it") && !own.contains("component"), "{own}");
}

const SHARE: &str = "kind = \"page\"\nroute = \"GET /share/:parts\"\nactor = \"public\"\ntitle = \"Share\"\n\n[input]\nparts = { type = \"int\", min = 0, max = 100 }\n\n[output]\neach = \"int\"\n\n[[example]]\nname = \"a hundred in four parts\"\ninput = { parts = 4 }\nok = { each = 25 }\n";
const SHARE_BODY: &str = "pub fn run(_cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    Ok(Output { each: 100 / input.parts })\n}\n";

/// An app with one page that panics when asked to share among nobody.
fn sharing(tag: &str, postgres: bool) -> PathBuf {
    let dir = tmp(tag);
    write(&dir, "kumi.toml", if postgres { "name = \"sharing\"\ndatabase = \"postgres\"\n" } else { "name = \"sharing\"\n" });
    write(&dir, "schema.sql", "CREATE TABLE notes (id BIGINT PRIMARY KEY, body TEXT NOT NULL);\n");
    script(&dir, "calc/share", SHARE, SHARE_BODY);
    write(&dir, "scripts/calc/share/view.html", "<p>Each gets {{ each }}.</p>\n");
    dir
}

/// `kumi` with arguments in an app: whether it succeeded, and what it said.
type Replay<'a> = &'a dyn Fn(&Path, &[&str]) -> (bool, String);

/// A script that panicked is answered with the server's error page, and `kumi replay`
/// answers the recorded call with the same page: made by the same function, with the link
/// back to the page the browser came from. So the replay of a plain panic says "the same
/// answer", where it said the answer differs (its page was titled otherwise).
fn a_panic_replays_as_the_page_that_was_sent(dir: &Path, tag: &str, env: &[(&str, &str)], replay: Replay) {
    let s = Served::start(dir, tag, &[], env);
    let from = format!("http://{}/share/4", s.addr);
    for referer in [None, Some(from.as_str())] {
        let mut headers = vec![("accept", "text/html")];
        headers.extend(referer.map(|r| ("referer", r)));
        let (status, head, body) = request(&s.addr, "GET", "/share/0", &headers, "");
        assert_eq!(status, 500, "{body}");
        assert!(body.contains("Error") && !body.contains("Internal"), "{body}");
        assert_eq!(referer.is_some(), body.contains(&format!("href=\"{from}\"")), "the page's link back:\n{body}");
        let id = head
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("x-kumi-call: ").map(|n| n.trim().to_string()))
            .unwrap_or_else(|| panic!("the failed call was not named:\n{head}"));
        let (ok, said) = replay(dir, &["replay", &id]);
        assert!(
            ok && said.contains("the same outcome as recorded (500 `panic`), and the same answer byte for byte"),
            "call {id} (referer {referer:?}):\n{said}"
        );
    }
}

#[test]
fn a_recorded_panic_replays_as_the_same_page() {
    let dir = sharing("first-user-2-panic", false);
    a_panic_replays_as_the_page_that_was_sent(&dir, "first-user-2-panic", &[], &|dir, args| kumi(dir, args));
}

#[test]
fn on_postgres_a_recorded_panic_replays_as_the_same_page() {
    let Some(pg) = Pg::start("first-user-2-panic") else { return };
    let dir = sharing("first-user-2-panic-pg", true);
    let pg_dir = pg.dir.to_string_lossy().to_string();
    a_panic_replays_as_the_page_that_was_sent(&dir, "first-user-2-panic-pg", &[("KUMI_PG_DIR", &pg_dir)], &|dir, args| pg.kumi(dir, args));
}

#[test]
fn schema_fragments_change_the_development_stamp() {
    let dir = sharing("schema-fragment", false);
    drop(Served::start(&dir, "schema-fragment-start", &[], &[]));
    let stamp = || std::fs::read_to_string(dir.join(".kumi/dev.schema")).unwrap();
    let before = stamp();
    write(&dir, "schema/visits.sql", "CREATE TABLE visits(id INTEGER PRIMARY KEY);");
    drop(Served::start(&dir, "schema-fragment-edit", &[], &[]));
    assert_ne!(stamp(), before);
    let db = rusqlite::Connection::open(dir.join(".kumi/dev.db")).unwrap();
    db.execute("INSERT INTO visits VALUES(1)", []).unwrap();
    drop(db);
    std::fs::remove_file(dir.join("schema/visits.sql")).unwrap();
    drop(Served::start(&dir, "schema-fragment-delete", &[], &[]));
    assert_eq!(stamp(), before);
}

/// What someone made by hand in the development database is there after a restart, also
/// when the seed file changed meanwhile; `kumi serve` says that it kept the database, and
/// that the seed's new rows are not in it. A changed schema makes it again, and that is said
/// with what changed.
#[test]
fn the_development_database_keeps_its_rows_until_the_schema_changes() {
    let dir = sharing("first-user-2-restart", false);
    write(&dir, "kumi.toml", "name = \"sharing\"\nseed = \"seed.sql\"\n");
    write(&dir, "seed.sql", "INSERT INTO notes (id, body) VALUES (1, 'from the seed');\n");
    let bodies = |dir: &Path| -> Vec<String> {
        let c = rusqlite::Connection::open(dir.join(".kumi/dev.db")).unwrap();
        let mut q = c.prepare("SELECT body FROM notes ORDER BY id").unwrap();
        q.query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect()
    };
    let first = Served::start(&dir, "first-user-2-restart-a", &[], &[]);
    assert!(!first.said().contains("development database is"), "a first start made nothing again and kept nothing:\n{}", first.said());
    drop(first);
    rusqlite::Connection::open(dir.join(".kumi/dev.db")).unwrap().execute("INSERT INTO notes (id, body) VALUES (2, 'made by hand')", []).unwrap();
    // Nothing changed: kept, and said.
    let again = Served::start(&dir, "first-user-2-restart-b", &[], &[]);
    let said = again.said();
    assert!(said.contains("kumi serve: the development database is kept, with its rows") && !said.contains("the seed file changed"), "{said}");
    drop(again);
    assert_eq!(bodies(&dir), ["from the seed", "made by hand"]);
    // The seed file changed: still kept, with a line on what is not in it and how to get it.
    write(&dir, "seed.sql", "INSERT INTO notes (id, body) VALUES (1, 'from the seed'), (3, 'new in the seed');\n");
    for tag in ["first-user-2-restart-c", "first-user-2-restart-d"] {
        let kept = Served::start(&dir, tag, &[], &[]);
        let said = kept.said();
        assert!(
            said.contains("kumi serve: the development database is kept, with its rows")
                && said.contains(
                    "kumi serve: the seed file changed since then, and its new rows are not in the database: `kumi serve --fresh` makes it again from the seed"
                ),
            "{said}"
        );
        drop(kept);
        assert_eq!(bodies(&dir), ["from the seed", "made by hand"]);
    }
    // Asked for: made again from the seed as it is now.
    let fresh = Served::start(&dir, "first-user-2-restart-e", &["--fresh"], &[]);
    assert!(
        fresh.said().contains("kumi serve: --fresh: the development database is made again from the seed, and the rows it held are gone"),
        "{}",
        fresh.said()
    );
    drop(fresh);
    assert_eq!(bodies(&dir), ["from the seed", "new in the seed"]);
    // An additive schema change: applied in place, keeping the development database's rows.
    rusqlite::Connection::open(dir.join(".kumi/dev.db")).unwrap().execute("INSERT INTO notes (id, body) VALUES (2, 'made by hand')", []).unwrap();
    write(&dir, "schema.sql", "CREATE TABLE notes (id BIGINT PRIMARY KEY, body TEXT NOT NULL);\nCREATE TABLE visits (id BIGINT PRIMARY KEY);\n");
    let additive = Served::start(&dir, "first-user-2-restart-f1", &[], &[]);
    assert!(
        additive.said().contains("kumi serve: schema.sql changed: applied 1 additive change to the development database in place, keeping its rows"),
        "{}",
        additive.said()
    );
    drop(additive);
    assert_eq!(bodies(&dir), ["from the seed", "made by hand", "new in the seed"]);
    // A non-additive schema change: made again from the seed, and it says that it was the schema.
    write(&dir, "schema.sql", "CREATE TABLE notes (id BIGINT PRIMARY KEY, body TEXT NOT NULL);\n");
    let changed = Served::start(&dir, "first-user-2-restart-f", &[], &[]);
    assert!(
        changed.said().contains("kumi serve: schema.sql changed: the development database is made again from the seed, and the rows it held are gone"),
        "{}",
        changed.said()
    );
    drop(changed);
    assert_eq!(bodies(&dir), ["from the seed", "new in the seed"]);
    // A database an older kumi made, known by one checksum of everything: kept when
    // nothing changed, and its record is written out in parts.
    let parts = std::fs::read_to_string(dir.join(".kumi/dev.schema")).unwrap();
    let all = parts.lines().find_map(|l| l.strip_prefix("all ")).unwrap_or_else(|| panic!("{parts}")).to_string();
    std::fs::write(dir.join(".kumi/dev.schema"), &all).unwrap();
    let older = Served::start(&dir, "first-user-2-restart-g", &[], &[]);
    assert!(older.said().contains("the development database is kept, with its rows"), "{}", older.said());
    drop(older);
    assert_eq!(std::fs::read_to_string(dir.join(".kumi/dev.schema")).unwrap(), parts);
}
