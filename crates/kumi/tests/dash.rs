//! The built-in dashboard, end to end: the example app is built and its binary is asked for
//! pages over HTTP, the way a browser would. The database file is opened beside the server to
//! see what a request really changed.
// Tables of cases pair a name with a function; a type alias for each would hide what a row is.
#![allow(clippy::type_complexity)]
use crate::tmpkit;
use kumi_rt::db::{Conn, Val};
use kumi_rt::sqlite::Sqlite;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

struct Server {
    child: Child,
    addr: String,
    db: PathBuf,
    seed: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for ext in ["", "-wal", "-shm", "-lock"] {
            let _ = std::fs::remove_file(format!("{}{ext}", self.db.display()));
        }
        let _ = std::fs::remove_file(&self.seed);
    }
}

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/invoicing").canonicalize().unwrap()
}

/// The example app's binary, built once for all tests here.
fn binary() -> &'static str {
    static BUILT: OnceLock<String> = OnceLock::new();
    BUILT.get_or_init(|| {
        let out = Command::new(env!("CARGO_BIN_EXE_kumi")).arg("build").arg("--dir").arg(example()).output().expect("run kumi build");
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).lines().last().unwrap().to_string()
    })
}

/// The example's seed, plus 120 customers to page through, two jobs and a message the worker
/// gave up on, and one job that is done.
fn seed() -> String {
    let mut sql = std::fs::read_to_string(example().join("seed.sql")).unwrap();
    for i in 0..120 {
        sql.push_str(&format!(
            "INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES ({}, 2, 'Bulk {i:03}', 'bulk{i}@example.com', 1790000000000);\n",
            1000 + i
        ));
    }
    let recent_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 - 60_000;
    sql.push_str(&format!(
        "INSERT INTO kumi_jobs (id, script, payload, run_at_ms, attempts, error) VALUES
           (901, 'billing/deliver_invoice', '{{\"invoice_id\":2}}', 0, 5, 'internal: the mail <server> said no'),
           (902, 'billing/deliver_invoice', '{{\"invoice_id\":3}}', 0, 5, 'internal: gone for good');
         INSERT INTO kumi_jobs (id, script, payload, run_at_ms, attempts, done_ms) VALUES (903, 'billing/deliver_invoice', '{{\"invoice_id\":1}}', 0, 0, {recent_ms});
         INSERT INTO kumi_outbox (id, to_addr, subject, body, created_ms, attempts, error) VALUES
           (801, 'pay@contoso.example', 'Stuck <b>message</b>', 'Hello,\n\n<i>this</i> never left.', {recent_ms}, 5, 'resend: 500 from the service');\n"
    ));
    sql
}

/// Start the example on a port the system picks. `dev` is `KUMI_DEV=1`; without it the server gets a secret.
fn start(name: &str, dev: bool, env: &[(&str, &str)]) -> Server {
    let db = tmpkit::own(std::env::temp_dir().join(format!("kumi-dash-{}-{name}.db", std::process::id())));
    let seed_file = tmpkit::own(std::env::temp_dir().join(format!("kumi-dash-{}-{name}.sql", std::process::id())));
    for ext in ["", "-wal", "-shm", "-lock"] {
        let _ = std::fs::remove_file(format!("{}{ext}", db.display()));
    }
    std::fs::write(&seed_file, seed()).unwrap();
    let mut cmd = Command::new(binary());
    cmd.env("KUMI_ADDR", "127.0.0.1:0").env("KUMI_DB", &db).env("KUMI_SEED", &seed_file);
    for gone in ["KUMI_DASHBOARD", "KUMI_DEV", "KUMI_SECRET", "KUMI_CALL_LOG", "KUMI_MAIL"] {
        cmd.env_remove(gone);
    }
    if dev {
        cmd.env("KUMI_DEV", "1");
    } else {
        cmd.env("KUMI_SECRET", "a secret for the dashboard tests");
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("start the app");
    // From here on the server and its files are cleaned up, also when a check below fails.
    let mut s = Server { child, addr: String::new(), db, seed: seed_file };
    let mut out = BufReader::new(s.child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert!(line.contains("listening on"), "the app did not start: {line}");
    s.addr = line.trim().rsplit("http://").next().unwrap().to_string();
    // Mail is printed to stdout: keep reading so the app never waits for us.
    std::thread::spawn(move || {
        let mut sink = String::new();
        while out.read_line(&mut sink).is_ok_and(|n| n > 0) {
            sink.clear();
        }
    });
    s
}

struct Reply {
    status: u16,
    head: String,
    body: String,
}

impl Reply {
    fn location(&self) -> &str {
        self.head.lines().find_map(|l| l.strip_prefix("location: ")).unwrap_or("")
    }
}

/// One request on its own connection, as a browser sends it. A `host` header in `headers`
/// replaces the server's own address.
fn request(s: &Server, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let mut c = TcpStream::connect(&s.addr).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
    if !headers.iter().any(|(k, _)| *k == "host") {
        req.push_str(&format!("host: {}\r\n", s.addr));
    }
    if !headers.iter().any(|(k, _)| *k == "accept") {
        req.push_str("accept: text/html\r\n");
    }
    if method == "POST" && !headers.iter().any(|(k, _)| *k == "content-type") {
        req.push_str("content-type: application/x-www-form-urlencoded\r\n");
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    c.write_all(req.as_bytes()).unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    Reply { status: head.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0), head: head.to_string(), body: body.to_string() }
}

const ADMIN: (&str, &str) = ("x-kumi-actor", "3:admin");
const ADA: (&str, &str) = ("x-kumi-actor", "1:user");

fn get(s: &Server, path: &str) -> Reply {
    request(s, "GET", path, &[ADMIN], "")
}

fn enc(v: &str) -> String {
    v.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

/// The form token a page carries for whoever `headers` say is asking.
fn token(s: &Server, headers: &[(&str, &str)]) -> String {
    let page = request(s, "GET", "/_kumi/data/new?t=customers", headers, "");
    assert_eq!(page.status, 200, "{}", page.body);
    let at = page.body.find("name=\"csrf\" value=\"").expect("the form carries a token") + 19;
    page.body[at..at + 32].to_string()
}

/// Post a dashboard form as the admin, with the token a page gave.
fn post(s: &Server, path: &str, fields: &[(&str, &str)]) -> Reply {
    let token = token(s, &[ADMIN]);
    let mut all = vec![("csrf", token.as_str())];
    all.extend_from_slice(fields);
    request(s, "POST", path, &[ADMIN], &form(&all))
}

fn db(s: &Server) -> Sqlite {
    Sqlite::open(s.db.to_str().unwrap()).unwrap()
}

fn int(c: &mut Sqlite, sql: &str) -> i64 {
    match c.query(sql, &[]).unwrap().first().and_then(|r| r.first()) {
        Some(Val::Int(n)) => *n,
        other => panic!("{sql}: expected a number, got {other:?}"),
    }
}

fn text(c: &mut Sqlite, sql: &str) -> Option<String> {
    match c.query(sql, &[]).unwrap().first().and_then(|r| r.first()) {
        Some(Val::Text(t)) => Some(t.clone()),
        Some(Val::Null) | None => None,
        other => panic!("{sql}: expected text, got {other:?}"),
    }
}

fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The table row of a page that mentions `needle`.
fn row_with<'a>(page: &'a str, needle: &str) -> &'a str {
    let at = page.find(needle).unwrap_or_else(|| panic!("the page does not mention {needle}:\n{page}"));
    let start = page[..at].rfind("<tr>").expect("inside a table row");
    let end = at + page[at..].find("</tr>").expect("the row ends");
    &page[start..end]
}

const PAGES: &[(&str, &str)] = &[
    ("/_kumi/", "Latest warnings and errors"),
    ("/_kumi", "Latest warnings and errors"),
    ("/_kumi/data", "Runtime tables"),
    ("/_kumi/data/rows?t=invoices", "Rows 1–3 of 3"),
    ("/_kumi/data/rows?t=kumi_jobs", "a runtime table, read-only here"),
    ("/_kumi/data/row?t=invoices&k.id=1", "Website work"),
    ("/_kumi/data/new?t=invoices", "Add the row"),
    ("/_kumi/audit", "Audit trail"),
    ("/_kumi/scripts", "invoices/show"),
    ("/_kumi/scripts/view?s=invoices/show", "GET /invoices/:id"),
    ("/_kumi/scripts/view?s=billing/remind_overdue", "daily 08:00"),
    ("/_kumi/jobs", "Schedules"),
    ("/_kumi/mail", "Recently sent"),
    ("/_kumi/mail/view?id=801", "never left."),
    ("/_kumi/logs", "Every source"),
    ("/_kumi/migrations", "Migrations"),
];

#[test]
fn it_is_off_unless_asked_for() {
    // A production start with no setting: nothing under /_kumi/ exists, for any method, and
    // the answer is the one every unknown path gets.
    let s = start("off", false, &[]);
    let unknown = request(&s, "GET", "/nope", &[], "");
    assert_eq!(unknown.status, 404);
    for (path, _) in PAGES.iter().chain(&[("/_kumi/dash.css", ""), ("/_kumi/dash.js", ""), ("/_kumi/x", "")]) {
        let r = request(&s, "GET", path, &[], "");
        assert_eq!((r.status, r.body.as_str()), (404, unknown.body.as_str()), "{path}");
    }
    let api = request(&s, "GET", "/_kumi/data", &[("accept", "application/json")], "");
    assert_eq!((api.status, api.body.as_str()), (404, request(&s, "GET", "/nope", &[("accept", "application/json")], "").body.as_str()));
    assert_eq!(request(&s, "POST", "/_kumi/data/delete", &[], "t=users&k.id=1").status, 404);
    assert_eq!(request(&s, "POST", "/nope", &[], "t=users&k.id=1").status, 404);
    assert_eq!(int(&mut db(&s), "SELECT COUNT(*) FROM users"), 3);
    // The live-page script is not part of the dashboard.
    assert_eq!(request(&s, "GET", "/_kumi/live.js", &[], "").status, 200);
    drop(s);
    // `off` also closes it where it would otherwise be open, and a setting that is not
    // understood opens nothing.
    for (name, setting) in [("off-dev", "off"), ("off-typo", "admin")] {
        let s = start(name, true, &[("KUMI_DASHBOARD", setting)]);
        assert_eq!(get(&s, "/_kumi/").status, 404, "KUMI_DASHBOARD={setting}");
        assert_eq!(get(&s, "/_kumi/data").status, 404, "KUMI_DASHBOARD={setting}");
    }
}

#[test]
fn a_role_gets_in_and_nobody_else_learns_it_is_there() {
    let s = start("role", false, &[("KUMI_DASHBOARD", "role:admin")]);
    let sign_in = |email: &str| {
        let r = request(
            &s,
            "POST",
            "/login",
            &[("content-type", "application/json"), ("accept", "application/json")],
            &format!("{{\"email\":\"{email}\",\"password\":\"invoicing-demo\"}}"),
        );
        assert_eq!(r.status, 200, "{}", r.body);
        let cookie = r.head.lines().find_map(|l| l.strip_prefix("set-cookie: ")).expect("a session cookie");
        cookie.split(';').next().unwrap().to_string()
    };
    let (ada, admin) = (sign_in("ada@example.com"), sign_in("admin@example.com"));
    let unknown = request(&s, "GET", "/nope", &[], "");
    // Signed out, or signed in without the role: the same 404 as any unknown path. The test
    // header means nothing outside development mode.
    for who in [vec![], vec![("cookie", ada.as_str())], vec![ADMIN], vec![("cookie", "kumi_session=3.admin.9999999999999.forged")]] {
        for path in ["/_kumi/", "/_kumi/data", "/_kumi/dash.css"] {
            let r = request(&s, "GET", path, &who, "");
            assert_eq!((r.status, r.body.as_str()), (404, unknown.body.as_str()), "{path} as {who:?}");
        }
        assert_eq!(request(&s, "POST", "/_kumi/data/delete", &who, "t=reminders&k.id=1").status, 404);
    }
    // The role: every page, and nothing kept by a cache in between.
    let me = [("cookie", admin.as_str())];
    let home = request(&s, "GET", "/_kumi/", &me, "");
    assert!(home.status == 200 && home.body.contains("Signed in as #3 admin."), "{}", home.body);
    assert!(home.head.contains("cache-control: no-store"), "{}", home.head);
    assert_eq!(request(&s, "GET", "/_kumi/data/rows?t=users", &me, "").status, 200);
    let css = request(&s, "GET", "/_kumi/dash.css", &me, "");
    assert!(css.status == 200 && css.head.contains("content-type: text/css") && css.body.contains("color-scheme:light dark"), "{}", css.head);

    // A change needs the token of the session that makes it.
    let mine = token(&s, &me);
    let delete = |headers: &[(&str, &str)], token: &str| {
        request(&s, "POST", "/_kumi/data/delete", headers, &form(&[("csrf", token), ("t", "reminders"), ("k.id", "1")]))
    };
    let mut c = db(&s);
    let reminders = |c: &mut Sqlite| int(c, "SELECT COUNT(*) FROM reminders");
    let r = delete(&me, "");
    assert!(r.status == 403 && r.body.contains("no longer valid"), "{}", r.body);
    assert_eq!(delete(&me, &"0".repeat(32)).status, 403);
    // Another session of the same admin has another token.
    std::thread::sleep(Duration::from_millis(5));
    let later = sign_in("admin@example.com");
    assert_ne!(later, admin);
    assert_eq!(delete(&[("cookie", later.as_str())], &mine).status, 403);
    // A page on another site: refused by the server before the dashboard sees it, even with the token.
    let cross = delete(&[("cookie", admin.as_str()), ("origin", "https://elsewhere.example")], &mine);
    assert!(cross.status == 403 && cross.body.contains("another site"), "{}", cross.body);
    assert_eq!(reminders(&mut c), 1);
    // The real thing.
    let done = delete(&[("cookie", admin.as_str()), ("origin", &format!("http://{}", s.addr))], &mine);
    assert!(done.status == 303 && done.location().ends_with("done=deleted"), "{} {}", done.status, done.head);
    assert_eq!(reminders(&mut c), 0);
    // The audit trail names the session's actor.
    assert_eq!(
        text(&mut c, "SELECT actor_id || ' ' || actor_role || ' ' || action || ' ' || tbl FROM kumi_audit").as_deref(),
        Some("3 admin delete reminders")
    );
}

#[test]
fn development_mode_opens_it_on_this_machine_only() {
    // No setting: open under a loopback host name, and only under one.
    let s = start("dev", true, &[]);
    let home = request(&s, "GET", "/_kumi/", &[], "");
    assert!(home.status == 200 && home.body.contains("Development mode: open to anyone on this machine."), "{}", home.body);
    let port = s.addr.rsplit(':').next().unwrap();
    assert_eq!(request(&s, "GET", "/_kumi/", &[("host", &format!("localhost:{port}"))], "").status, 200);
    for host in ["elsewhere.example", &format!("elsewhere.example:{port}"), &format!("127.0.0.1.elsewhere.example:{port}")] {
        assert_eq!(request(&s, "GET", "/_kumi/", &[("host", host)], "").status, 404, "{host}");
        assert_eq!(request(&s, "GET", "/_kumi/data/rows?t=users", &[("host", host)], "").status, 404, "{host}");
    }
    // Changes still need the token, which only a page from this server carries.
    let post = |token: &str| request(&s, "POST", "/_kumi/data/delete", &[], &form(&[("csrf", token), ("t", "reminders"), ("k.id", "1")]));
    assert_eq!(post("").status, 403);
    assert_eq!(int(&mut db(&s), "SELECT COUNT(*) FROM reminders"), 1);
    assert_eq!(post(&token(&s, &[])).status, 303);
    assert_eq!(int(&mut db(&s), "SELECT COUNT(*) FROM reminders"), 0);
    // Nobody in particular did it.
    assert_eq!(int(&mut db(&s), "SELECT COUNT(*) FROM kumi_audit WHERE actor_id IS NULL AND action = 'delete'"), 1);
    drop(s);
    // A role set in development mode is asked for there too.
    let s = start("dev-role", true, &[("KUMI_DASHBOARD", "role:admin")]);
    assert_eq!(request(&s, "GET", "/_kumi/", &[], "").status, 404);
    assert_eq!(request(&s, "GET", "/_kumi/", &[ADA], "").status, 404);
    assert_eq!(request(&s, "GET", "/_kumi/", &[ADMIN], "").status, 200);
}

#[test]
fn every_page_renders_for_an_admin() {
    let s = start("pages", true, &[("KUMI_DASHBOARD", "role:admin"), ("KUMI_CALL_LOG", "1")]);
    let css = get(&s, "/_kumi/dash.css");
    let js = get(&s, "/_kumi/dash.js");
    assert!(css.status == 200 && js.status == 200 && js.head.contains("content-type: text/javascript"), "{}", js.head);
    println!("page weight: stylesheet {} bytes (once, then cached), script {} bytes (only on pages that refresh)", css.body.len(), js.body.len());
    for (path, marker) in PAGES {
        let r = get(&s, path);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert!(r.body.contains(marker), "{path} does not say `{marker}`:\n{}", r.body);
        // One document, one stylesheet, and no script unless the page keeps itself fresh or edits cells inline.
        assert!(r.body.starts_with("<!doctype html>") && r.body.ends_with("</html>"), "{path}");
        assert!(r.body.contains("<link rel=\"stylesheet\" href=\"/_kumi/dash.css?v="), "{path}");
        assert_eq!(r.body.contains("<script"), r.body.contains("data-refresh=") || r.body.contains("data-t=\""), "{path}");
        assert!(!r.body.contains(" style=\""), "{path}: no inline styles");
        println!("page weight: {path} {} bytes of HTML", r.body.len());
    }
    // A page the dashboard does not have is its own 404; a GET-only page refuses a POST.
    let r = get(&s, "/_kumi/nowhere");
    assert!(r.status == 404 && r.body.contains("The dashboard has no such page."), "{}", r.body);
    assert_eq!(request(&s, "POST", "/_kumi/data", &[ADMIN], "").status, 405);
    assert_eq!(get(&s, "/_kumi/scripts/view?s=no/such").status, 404);
    assert_eq!(get(&s, "/_kumi/mail/view?id=5").status, 404);
    // The log page filters by level and source, and can stand still.
    let logs = get(&s, "/_kumi/logs?level=error&source=job&auto=0");
    assert!(logs.status == 200 && logs.body.contains("Paused.") && !logs.body.contains("<script"), "{}", logs.body);
}

#[test]
fn the_data_browser_lists_pages_filters_and_sorts() {
    let s = start("browse", true, &[("KUMI_DASHBOARD", "role:admin")]);
    let page = |path: &str| {
        let r = get(&s, path);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.body
    };
    // The app's tables with their sizes, and the runtime's own after them.
    let tables = page("/_kumi/data");
    for (table, rows) in [("customers", "123"), ("invoices", "3"), ("users", "3"), ("kumi_jobs", "3"), ("kumi_outbox", "1")] {
        assert!(row_with(&tables, &format!(">{table}</a>")).contains(&format!("<td class=\"n\">{rows}</td>")), "{table}:\n{tables}");
    }
    assert!(
        tables.find(">users</a>").unwrap() < tables.find("Runtime tables").unwrap()
            && tables.find("Runtime tables").unwrap() < tables.find(">kumi_jobs</a>").unwrap()
    );

    // Columns with their types; pages of fifty.
    let first = page("/_kumi/data/rows?t=customers");
    assert!(first.contains(">id</a><small>integer · key</small>") && first.contains(">name</a><small>text</small>"), "{first}");
    assert!(first.contains("Rows 1–50 of 123") && first.contains("page=2\">Next ›</a>") && !first.contains("Previous"), "{first}");
    assert_eq!(first.matches(">Edit</a>").count(), 50);
    let last = page("/_kumi/data/rows?t=customers&page=3");
    assert!(last.contains("Rows 101–123 of 123") && last.contains("‹ Previous") && !last.contains("Next ›"), "{last}");
    assert_eq!(last.matches(">Edit</a>").count(), 23);
    assert!(page("/_kumi/data/rows?t=customers&page=9").contains("No rows this far down."));

    // Sorting, either way; the next page keeps the order.
    let down = page("/_kumi/data/rows?t=customers&sort=name&dir=desc");
    let at = |body: &str, needle: &str| body.find(needle).unwrap_or_else(|| panic!("no {needle}"));
    assert!(
        at(&down, ">Northwind<") < at(&down, ">Fabrikam<")
            && at(&down, ">Fabrikam<") < at(&down, ">Bulk 119<")
            && at(&down, ">Bulk 119<") < at(&down, ">Bulk 118<")
    );
    assert!(down.contains("sort=name\">name ↓</a>") && down.contains("sort=name&amp;dir=desc&amp;page=2\">Next ›"), "{down}");
    let up = page("/_kumi/data/rows?t=customers&sort=name");
    assert!(at(&up, ">Bulk 000<") < at(&up, ">Bulk 001<") && up.contains("sort=name&amp;dir=desc\">name ↑</a>") && !up.contains(">Northwind<"), "{up}");

    // A filter on one column, with the count of what matches.
    let found = page("/_kumi/data/rows?t=customers&col=name&op=contains&q=BULK+01");
    assert!(found.contains("Rows 1–10 of 10") && found.contains(">Bulk 010<") && found.contains(">Bulk 019<") && !found.contains(">Bulk 020<"), "{found}");
    assert!(
        found.contains("<option selected>name</option>") && found.contains("<option value=\"contains\" selected>") && found.contains("value=\"BULK 01\""),
        "{found}"
    );
    let mine = page("/_kumi/data/rows?t=customers&col=owner_id&op=eq&q=1");
    assert!(mine.contains("Rows 1–2 of 2") && mine.contains(">Northwind<") && mine.contains(">Fabrikam<"), "{mine}");
    assert!(page("/_kumi/data/rows?t=invoices&col=note&op=null").contains("Rows 1–2 of 2"));
    assert!(page("/_kumi/data/rows?t=invoices&col=total&op=gt&q=40000&sort=total&dir=desc").contains("Rows 1–2 of 2"));
    assert!(page("/_kumi/data/rows?t=customers&col=name&op=eq&q=nobody").contains("No rows match the filter."));
    assert!(page("/_kumi/data/rows?t=reminders&col=id&op=gt&q=5").contains("No rows match the filter."));
    // Milliseconds say what time they are; NULL is not the word "NULL".
    let invoices = page("/_kumi/data/rows?t=invoices");
    assert!(
        invoices.contains("title=\"2026-09-21 14:15:00 UTC")
            && invoices.contains(">1790000100000</td>")
            && invoices.contains("class=\"dim ed\"")
            && invoices.contains(">NULL</td>"),
        "{invoices}"
    );

    // A table or a column the database does not have is refused by name, and a value is only
    // ever a value.
    let mut c = db(&s);
    let before = int(&mut c, "SELECT COUNT(*) FROM sqlite_master");
    for (path, status, says) in [
        ("/_kumi/data/rows?t=nope", 404, "There is no table named nope."),
        ("/_kumi/data/rows?t=users%3B+DROP+TABLE+users", 404, "There is no table named users; DROP TABLE users."),
        ("/_kumi/data/rows?t=USERS", 404, "There is no table named USERS."),
        ("/_kumi/data/rows?t=sqlite_master", 404, "There is no table named sqlite_master."),
        ("/_kumi/data/rows", 400, "names no table"),
        ("/_kumi/data/rows?t=users&sort=nope", 400, "users has no column named nope."),
        ("/_kumi/data/rows?t=users&sort=id%3B+DROP+TABLE+users", 400, "users has no column named id; DROP TABLE users."),
        ("/_kumi/data/rows?t=users&col=email%22+OR+1%3D1&op=eq&q=x", 400, "users has no column named email&quot; OR 1=1."),
        ("/_kumi/data/rows?t=users&col=email&op=like&q=x", 400, "is not a filter the dashboard knows"),
        ("/_kumi/data/rows?t=users&col=id&op=eq&q=one", 400, "is not a whole number"),
        ("/_kumi/data/rows?t=customers&page=99999", 400, "Paging stops"),
        ("/_kumi/data/row?t=nope&k.id=1", 404, "There is no table named nope."),
        ("/_kumi/data/row?t=users&k.id=77", 404, "users has no row with id 77."),
        ("/_kumi/data/row?t=users", 400, "does not say which row"),
        ("/_kumi/data/new?t=nope", 404, "There is no table named nope."),
    ] {
        let r = get(&s, path);
        assert!(r.status == status && r.body.contains(says), "{path}: {} {}", r.status, r.body);
    }
    let injected = page("/_kumi/data/rows?t=users&col=email&op=eq&q=x%27+OR+%271%27%3D%271");
    assert!(injected.contains("No rows match the filter."), "{injected}");
    assert_eq!((int(&mut c, "SELECT COUNT(*) FROM users"), int(&mut c, "SELECT COUNT(*) FROM sqlite_master")), (3, before));
    // Nothing above was a change, so there is no audit table yet.
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM sqlite_master WHERE name = 'kumi_audit'"), 0);
    assert!(page("/_kumi/audit").contains("No changes have been made through the dashboard yet."));
}

#[test]
fn rows_are_added_changed_and_deleted_and_every_change_is_audited() {
    let s = start("write", true, &[("KUMI_DASHBOARD", "role:admin")]);
    let mut c = db(&s);
    let nasty = "<script>alert(\"x\")</script> O'Neil & Sons";
    let escaped = "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt; O&#39;Neil &amp; Sons";
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM sqlite_master WHERE name = 'kumi_audit'"), 0);

    // A live page of invoice 1 is open while the dashboard changes things.
    let mut live = TcpStream::connect(&s.addr).unwrap();
    live.write_all(format!("GET /invoices/1 HTTP/1.1\r\nhost: {}\r\naccept: text/event-stream\r\nx-kumi-actor: 1:user\r\n\r\n", s.addr).as_bytes()).unwrap();
    live.set_read_timeout(Some(Duration::from_millis(1500))).unwrap();
    let mut pushed = String::new();
    let mut read_live = |pushed: &mut String| {
        let mut buf = [0u8; 16384];
        while let Ok(n) = live.read(&mut buf) {
            if n == 0 {
                break;
            }
            pushed.push_str(&String::from_utf8_lossy(&buf[..n]));
            if pushed.contains("event: html") {
                break;
            }
        }
    };

    // Add a row: the id is left to the database, and the text is stored as typed.
    let added = post(
        &s,
        "/_kumi/data/insert",
        &[("t", "customers"), ("v.id", ""), ("v.owner_id", "1"), ("v.name", nasty), ("v.email", "o@example.com"), ("v.created_ms", "5")],
    );
    let id = int(&mut c, "SELECT MAX(id) FROM customers");
    assert_eq!((added.status, added.location()), (303, format!("/_kumi/data/row?t=customers&k.id={id}&done=inserted").as_str()), "{}", added.body);
    assert_eq!(id, 1120);
    assert_eq!(text(&mut c, &format!("SELECT name FROM customers WHERE id = {id}")).as_deref(), Some(nasty));
    // Shown escaped wherever it appears: the row's form, the table, the audit trail.
    for path in [added.location().to_string(), "/_kumi/data/rows?t=customers&col=name&op=contains&q=script".to_string(), "/_kumi/audit".to_string()] {
        let r = get(&s, &path);
        assert!(r.status == 200 && !r.body.contains("<script>alert") && !r.body.contains("O'Neil"), "{path}:\n{}", r.body);
        assert!(r.body.contains("&lt;script&gt;alert(") && r.body.contains("O&#39;Neil &amp; Sons"), "{path}:\n{}", r.body);
    }
    assert!(get(&s, added.location()).body.contains(&format!("\n{escaped}</textarea>")));
    assert!(get(&s, added.location()).body.contains("Row added."));

    // Nothing changes on a GET, whatever it carries, and nothing without the token.
    let token = token(&s, &[ADMIN]);
    for action in ["insert", "update", "delete"] {
        let r = get(&s, &format!("/_kumi/data/{action}?csrf={token}&t=customers&k.id={id}&v.name=Changed"));
        assert!(r.status == 405 && r.body.contains("answers POST only"), "{action}: {} {}", r.status, r.body);
        let r = request(&s, "POST", &format!("/_kumi/data/{action}"), &[ADMIN], &form(&[("t", "customers"), ("k.id", &id.to_string()), ("v.name", "Changed")]));
        assert_eq!(r.status, 403, "{action}: {}", r.body);
        let r = request(
            &s,
            "POST",
            &format!("/_kumi/data/{action}?csrf={token}"),
            &[ADMIN],
            &form(&[("t", "customers"), ("k.id", &id.to_string()), ("v.name", "Changed")]),
        );
        assert_eq!(r.status, 403, "{action}: the token belongs in the form");
    }
    assert_eq!(text(&mut c, &format!("SELECT name FROM customers WHERE id = {id}")).as_deref(), Some(nasty));
    assert_eq!((int(&mut c, "SELECT COUNT(*) FROM customers"), int(&mut c, "SELECT COUNT(*) FROM kumi_audit")), (124, 1));

    // Change it. Only what differs is written; the form's line breaks arrive as CR LF.
    let key = id.to_string();
    let same = [
        ("t", "customers"),
        ("k.id", key.as_str()),
        ("v.id", key.as_str()),
        ("v.owner_id", "1"),
        ("v.name", nasty),
        ("v.email", "o@example.com"),
        ("v.created_ms", "5"),
    ];
    let r = post(&s, "/_kumi/data/update", &same);
    assert!(r.status == 303 && r.location().ends_with("done=unchanged"), "{} {}", r.status, r.body);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_audit"), 1);
    let r = post(&s, "/_kumi/data/update", &[("t", "customers"), ("k.id", &key), ("v.name", "Two\r\nlines"), ("v.owner_id", "2")]);
    assert!(r.status == 303 && r.location().ends_with("done=updated"), "{} {}", r.status, r.body);
    assert_eq!(
        text(&mut c, &format!("SELECT name || '|' || owner_id || '|' || email FROM customers WHERE id = {id}")).as_deref(),
        Some("Two\nlines|2|o@example.com")
    );
    let r = post(&s, "/_kumi/data/update", &[("t", "customers"), ("k.id", &key), ("v.name", "Two\r\nlines")]);
    assert!(r.location().ends_with("done=unchanged"), "{}", r.location());

    // What the database or the column's type refuses is said on the form, with what was typed.
    let r = post(&s, "/_kumi/data/update", &[("t", "customers"), ("k.id", &key), ("v.name", "Typed <b>"), ("v.owner_id", "many")]);
    assert!(
        r.status == 400
            && r.body.contains("Not saved. owner_id: `many` is not a whole number")
            && r.body.contains("value=\"many\"")
            && r.body.contains("Typed &lt;b&gt;"),
        "{} {}",
        r.status,
        r.body
    );
    let r = post(&s, "/_kumi/data/update", &[("t", "customers"), ("k.id", &key), ("v.owner_id", "999")]);
    assert!(r.status == 422 && r.body.contains("Not saved.") && r.body.contains("FOREIGN KEY"), "{} {}", r.status, r.body);
    let r = post(&s, "/_kumi/data/update", &[("t", "invoices"), ("k.id", "1"), ("v.status", "lost")]);
    assert!(r.status == 422 && r.body.contains("CHECK constraint"), "{} {}", r.status, r.body);
    let r = post(&s, "/_kumi/data/insert", &[("t", "customers"), ("v.name", "No owner")]);
    assert!(r.status == 400 && r.body.contains("Not added. owner_id needs a value") && r.body.contains("No owner"), "{} {}", r.status, r.body);
    let r = post(&s, "/_kumi/data/update", &[("t", "customers"), ("k.id", "4040"), ("v.name", "x")]);
    assert!(r.status == 404 && r.body.contains("customers has no row with id 4040 any more."), "{} {}", r.status, r.body);
    assert_eq!(text(&mut c, &format!("SELECT name || '|' || owner_id FROM customers WHERE id = {id}")).as_deref(), Some("Two\nlines|2"));
    assert_eq!((int(&mut c, "SELECT COUNT(*) FROM customers"), int(&mut c, "SELECT COUNT(*) FROM kumi_audit")), (124, 2));

    // NULL and the empty text are different things, and the form can say which.
    let r = post(&s, "/_kumi/data/update", &[("t", "invoices"), ("k.id", "1"), ("v.note", ""), ("n.note", "on")]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM invoices WHERE id = 1 AND note IS NULL"), 1);
    // The live page of that invoice was pushed a fresh render, as after a script's write.
    read_live(&mut pushed);
    assert!(pushed.contains("event: html") && !pushed.contains("Website work"), "{pushed}");
    let r = post(&s, "/_kumi/data/update", &[("t", "invoices"), ("k.id", "1"), ("v.note", "")]);
    assert_eq!(r.status, 303, "{}", r.body);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM invoices WHERE id = 1 AND note = ''"), 1);
    // A number column that may be NULL is NULL when left empty.
    assert_eq!(post(&s, "/_kumi/data/update", &[("t", "invoices"), ("k.id", "2"), ("v.sent_ms", "")]).status, 303);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM invoices WHERE id = 2 AND sent_ms IS NULL"), 1);

    // Delete. A row something else points at stays, with the reason.
    let r = post(&s, "/_kumi/data/delete", &[("t", "users"), ("k.id", "1")]);
    assert!(r.status == 422 && r.body.contains("Not deleted.") && r.body.contains("FOREIGN KEY"), "{} {}", r.status, r.body);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM users"), 3);
    let r = post(&s, "/_kumi/data/delete", &[("t", "customers"), ("k.id", &key)]);
    assert_eq!((r.status, r.location()), (303, "/_kumi/data/rows?t=customers&done=deleted"), "{}", r.body);
    assert_eq!(int(&mut c, &format!("SELECT COUNT(*) FROM customers WHERE id = {id}")), 0);
    assert_eq!(post(&s, "/_kumi/data/delete", &[("t", "customers"), ("k.id", &key)]).status, 404);

    // The audit trail: who, what, which row, before and after.
    let trail = c.query("SELECT id, actor_id, actor_role, action, tbl, row_key, before_json, after_json FROM kumi_audit ORDER BY id", &[]).unwrap();
    let line = |i: usize| {
        trail[i]
            .iter()
            .map(|v| match v {
                Val::Null => "-".to_string(),
                Val::Int(n) => n.to_string(),
                Val::Float(f) => f.to_string(),
                Val::Text(t) => t.clone(),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(trail.len(), 6);
    let nasty_json = "\"<script>alert(\\\"x\\\")</script> O'Neil & Sons\"";
    assert_eq!(
        line(0),
        [
            "1",
            "3",
            "admin",
            "insert",
            "customers",
            "{\"id\":1120}",
            "-",
            &format!("{{\"id\":1120,\"owner_id\":1,\"name\":{nasty_json},\"email\":\"o@example.com\",\"created_ms\":5}}")
        ]
    );
    assert_eq!(line(1)[..6], ["2", "3", "admin", "update", "customers", "{\"id\":1120}"]);
    assert_eq!(line(1)[6], format!("{{\"id\":1120,\"owner_id\":1,\"name\":{nasty_json},\"email\":\"o@example.com\",\"created_ms\":5}}"));
    assert_eq!(line(1)[7], "{\"id\":1120,\"owner_id\":2,\"name\":\"Two\\nlines\",\"email\":\"o@example.com\",\"created_ms\":5}");
    assert_eq!((line(2)[3].as_str(), line(2)[4].as_str(), line(2)[5].as_str()), ("update", "invoices", "{\"id\":1}"));
    assert!(line(2)[6].contains("\"note\":\"Website work\"") && line(2)[7].contains("\"note\":null"), "{:?}", line(2));
    assert_eq!(
        (line(5)[3].as_str(), line(5)[6].as_str(), line(5)[7].as_str()),
        ("delete", "{\"id\":1120,\"owner_id\":2,\"name\":\"Two\\nlines\",\"email\":\"o@example.com\",\"created_ms\":5}", "-")
    );
    let page = get(&s, "/_kumi/audit").body;
    assert!(page.contains("<b>owner_id</b>: 1 → 2") && page.contains("<b>note</b>: &quot;Website work&quot; → null") && page.contains("#3 admin"), "{page}");
    let only = get(&s, "/_kumi/audit?t=invoices").body;
    assert!(only.contains("Showing <b>invoices</b> only") && !only.contains("owner_id</b>: 1 → 2"), "{only}");

    // The runtime's tables are shown, never changed.
    let jobs = int(&mut c, "SELECT COUNT(*) FROM kumi_jobs");
    let schema = text(&mut c, "SELECT value FROM kumi_meta WHERE key = 'schema'");
    for r in [
        post(&s, "/_kumi/data/insert", &[("t", "kumi_jobs"), ("v.script", "billing/deliver_invoice"), ("v.payload", "{}"), ("v.run_at_ms", "0")]),
        post(&s, "/_kumi/data/update", &[("t", "kumi_meta"), ("k.key", "schema"), ("v.value", "changed")]),
        post(&s, "/_kumi/data/delete", &[("t", "kumi_jobs"), ("k.id", "901")]),
        post(&s, "/_kumi/data/delete", &[("t", "kumi_audit"), ("k.id", "1")]),
        get(&s, "/_kumi/data/new?t=kumi_jobs"),
        get(&s, "/_kumi/data/row?t=kumi_jobs&k.id=901"),
    ] {
        assert!(r.status == 403 && r.body.contains("belongs to the runtime"), "{} {}", r.status, r.body);
    }
    assert_eq!(
        (
            int(&mut c, "SELECT COUNT(*) FROM kumi_jobs"),
            text(&mut c, "SELECT value FROM kumi_meta WHERE key = 'schema'"),
            int(&mut c, "SELECT COUNT(*) FROM kumi_audit")
        ),
        (jobs, schema, 6)
    );
    let runtime = get(&s, "/_kumi/data/rows?t=kumi_audit").body;
    assert!(runtime.contains("Rows 1–6 of 6") && !runtime.contains("Add a row") && !runtime.contains(">Edit</a>"), "{runtime}");
    // A table that is not there is refused before anything else happens.
    assert_eq!(post(&s, "/_kumi/data/insert", &[("t", "customers; DROP TABLE customers"), ("v.name", "x")]).status, 404);
    assert_eq!(post(&s, "/_kumi/data/delete", &[("t", "customers"), ("k.id", "1 OR 1=1")]).status, 400);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM customers"), 123);
}

#[test]
fn failed_jobs_schedules_and_mail_can_be_set_going_again() {
    let s = start("queue", true, &[("KUMI_DASHBOARD", "role:admin")]);
    let mut c = db(&s);
    // What the worker gave up on, with its error, escaped.
    let jobs = get(&s, "/_kumi/jobs").body;
    let failed = row_with(&jobs, "<td class=\"n\">901</td>");
    assert!(
        failed.contains("billing/deliver_invoice")
            && failed.contains("{&quot;invoice_id&quot;:2}")
            && failed.contains("internal: the mail &lt;server&gt; said no"),
        "{failed}"
    );
    assert!(
        failed.contains("action=\"/_kumi/jobs/retry\"") && failed.contains("action=\"/_kumi/jobs/delete\"") && failed.contains("<td class=\"n\">5</td>"),
        "{failed}"
    );
    assert!(
        jobs.contains("<h2>Failed <span class=\"dim\">2</span></h2>") && row_with(&jobs, "<td class=\"n\">903</td>").contains("invoice_id&quot;:1"),
        "{jobs}"
    );
    // Buttons are posts.
    assert_eq!(get(&s, "/_kumi/jobs/retry?id=901").status, 405);
    assert_eq!(request(&s, "POST", "/_kumi/jobs/retry", &[ADMIN], "id=901").status, 403);
    assert_eq!(int(&mut c, "SELECT attempts FROM kumi_jobs WHERE id = 901"), 5);

    // Run one again: it gets its attempts back, the worker wakes, and this time it delivers.
    let r = post(&s, "/_kumi/jobs/retry", &[("id", "901")]);
    assert_eq!((r.status, r.location()), (303, "/_kumi/jobs?done=retried"), "{}", r.body);
    eventually("job 901 has run", || int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE id = 901 AND done_ms IS NOT NULL AND error IS NULL") == 1);
    eventually("its mail has gone out", || {
        int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE subject = 'Invoice #2 from Invoicing' AND sent_ms IS NOT NULL") == 1
    });
    // Delete the other. Neither button does anything to a job that is not failed.
    let r = post(&s, "/_kumi/jobs/delete", &[("id", "902")]);
    assert_eq!((r.status, r.location()), (303, "/_kumi/jobs?done=job_deleted"), "{}", r.body);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE id = 902"), 0);
    for (action, id, status) in [("retry", "903", 409), ("delete", "903", 409), ("retry", "902", 404), ("delete", "4040", 404)] {
        let r = post(&s, &format!("/_kumi/jobs/{action}"), &[("id", id)]);
        assert!(r.status == status && r.location().is_empty() && r.body.contains("Nothing was changed."), "{action} {id}: {} {}", r.status, r.body);
    }
    assert_eq!(post(&s, "/_kumi/jobs/delete", &[("id", "x")]).status, 400);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE id = 903 AND done_ms IS NOT NULL"), 1);
    let jobs = get(&s, "/_kumi/jobs?done=retried").body;
    assert!(jobs.contains("Queued to run again.") && jobs.contains("No job has been given up on.") && jobs.contains("<td class=\"n\">901</td>"), "{jobs}");

    // A schedule: its text, when it is next due, and a button that runs it now.
    eventually("the worker has written the schedule", || int(&mut c, "SELECT COUNT(*) FROM kumi_schedules") == 1);
    let jobs = get(&s, "/_kumi/jobs").body;
    let schedule = row_with(&jobs, "daily 08:00");
    assert!(
        schedule.contains("billing/remind_overdue") && schedule.contains("not run yet") && schedule.contains("never") && schedule.contains(">in "),
        "{schedule}"
    );
    let next = int(&mut c, "SELECT next_ms FROM kumi_schedules");
    let r = post(&s, "/_kumi/schedules/run", &[("script", "billing/remind_overdue")]);
    assert_eq!((r.status, r.location()), (303, "/_kumi/jobs?done=scheduled"), "{}", r.body);
    eventually("the scheduled job has run", || {
        int(
            &mut c,
            "SELECT COUNT(*) FROM kumi_schedules s JOIN kumi_jobs j ON j.id = s.last_job WHERE j.done_ms IS NOT NULL AND j.script = 'billing/remind_overdue'",
        ) == 1
    });
    // Its due time did not move, and the page says how the run went.
    assert_eq!(int(&mut c, "SELECT next_ms FROM kumi_schedules"), next);
    let schedule = get(&s, "/_kumi/jobs").body;
    assert!(row_with(&schedule, "daily 08:00").contains("<span class=\"b ok\">done</span>"), "{schedule}");
    // A second run replaces the first one's finished queue row.
    assert_eq!(post(&s, "/_kumi/schedules/run", &[("script", "billing/remind_overdue")]).location(), "/_kumi/jobs?done=scheduled");
    eventually("the second run is done", || int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'billing/remind_overdue' AND done_ms IS NOT NULL") == 1);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE script = 'billing/remind_overdue'"), 1);
    // Only a job with a schedule can be run this way.
    assert_eq!(post(&s, "/_kumi/schedules/run", &[("script", "billing/deliver_invoice")]).status, 404);
    assert_eq!(post(&s, "/_kumi/schedules/run", &[("script", "nope")]).status, 404);
    assert_eq!(get(&s, "/_kumi/schedules/run?script=billing/remind_overdue").status, 405);
    // Pause and resume a schedule at runtime from the dashboard.
    let p = post(&s, "/_kumi/schedules/pause", &[("script", "billing/remind_overdue")]);
    assert_eq!((p.status, p.location()), (303, "/_kumi/jobs?done=schedule_paused"), "{}", p.body);
    let paused_page = get(&s, "/_kumi/jobs").body;
    assert!(row_with(&paused_page, "daily 08:00").contains("<span class=\"b warn\">paused</span>"), "{paused_page}");
    assert!(row_with(&paused_page, "daily 08:00").contains("/_kumi/schedules/resume"), "{paused_page}");
    assert_eq!(post(&s, "/_kumi/schedules/pause", &[("script", "billing/remind_overdue")]).status, 409);
    let res = post(&s, "/_kumi/schedules/resume", &[("script", "billing/remind_overdue")]);
    assert_eq!((res.status, res.location()), (303, "/_kumi/jobs?done=schedule_resumed"), "{}", res.body);
    assert_eq!(post(&s, "/_kumi/schedules/resume", &[("script", "billing/remind_overdue")]).status, 409);

    // Mail: the failed message, read in full, and sent again.
    let mail = get(&s, "/_kumi/mail").body;
    let stuck = row_with(&mail, "<td class=\"n\">801</td>");
    assert!(
        stuck.contains("pay@contoso.example")
            && stuck.contains("Stuck &lt;b&gt;message&lt;/b&gt;")
            && stuck.contains("resend: 500 from the service")
            && stuck.contains("Send again"),
        "{stuck}"
    );
    assert!(mail.contains("Invoice #2 from Invoicing"), "{mail}");
    let one = get(&s, "/_kumi/mail/view?id=801").body;
    assert!(
        one.contains("<pre>Hello,\n\n&lt;i&gt;this&lt;/i&gt; never left.</pre>")
            && one.contains("<span class=\"b bad\">failed</span>")
            && one.contains("Send again"),
        "{one}"
    );
    let r = post(&s, "/_kumi/mail/retry", &[("id", "801")]);
    assert_eq!((r.status, r.location()), (303, "/_kumi/mail?done=mail_retried"), "{}", r.body);
    eventually("the message is sent", || int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE id = 801 AND sent_ms IS NOT NULL") == 1);
    eventually("the message's error went with its failed attempts", || int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE id = 801 AND error IS NULL") == 1);
    let again = post(&s, "/_kumi/mail/retry", &[("id", "801")]);
    assert!(again.status == 409 && again.body.contains("Message 801 has been sent"), "{} {}", again.status, again.body);
    let one = get(&s, "/_kumi/mail/view?id=801").body;
    assert!(one.contains("<span class=\"b ok\">sent</span>") && !one.contains("<button") && !one.contains("Last error"), "{one}");

    // Each button left a line in the audit trail.
    let actions: Vec<String> = c
        .query("SELECT action || ' ' || tbl || ' ' || row_key FROM kumi_audit ORDER BY id", &[])
        .unwrap()
        .iter()
        .map(|r| if let Val::Text(t) = &r[0] { t.clone() } else { String::new() })
        .collect();
    assert_eq!(
        actions,
        [
            "job.retry kumi_jobs {\"id\":901}",
            "job.delete kumi_jobs {\"id\":902}",
            "schedule.run kumi_schedules {\"script\":\"billing/remind_overdue\"}",
            "schedule.run kumi_schedules {\"script\":\"billing/remind_overdue\"}",
            "schedule.pause kumi_schedules {\"script\":\"billing/remind_overdue\"}",
            "schedule.resume kumi_schedules {\"script\":\"billing/remind_overdue\"}",
            "mail.retry kumi_outbox {\"id\":801}"
        ]
    );
    assert!(text(&mut c, "SELECT before_json FROM kumi_audit WHERE action = 'job.delete'").unwrap().contains("gone for good"));
    // And the overview counts what is left.
    let home = get(&s, "/_kumi/").body;
    assert!(home.contains("<b class=\"\">0</b><span>jobs failed</span>") && home.contains("<b class=\"\">0</b><span>mail failed</span>"), "{home}");
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A button pressed for something that is not in the state the button is for (an id the queue
/// does not have, a job that is done or still waiting, a schedule whose run still waits) is not
/// answered like a success: no redirect, a page that says nothing was changed, and no line in
/// the audit trail.
#[test]
fn a_button_that_changes_nothing_says_so_and_audits_nothing() {
    let s = start("unchanged", true, &[("KUMI_DASHBOARD", "role:admin")]);
    let mut c = db(&s);
    eventually("the worker has written the schedule", || int(&mut c, "SELECT COUNT(*) FROM kumi_schedules") == 1);
    let recent = now_ms() - 60_000;
    let later = now_ms() + 86_400_000;
    // A job and a message that have failed twice and wait for their next try, a message that
    // was sent, and a schedule whose last run is that waiting job.
    c.batch(&format!(
        "INSERT INTO kumi_jobs (id, script, payload, run_at_ms, attempts, error) VALUES (950, 'billing/remind_overdue', '{{}}', {later}, 2, 'internal: earlier');
         INSERT INTO kumi_outbox (id, to_addr, subject, body, created_ms, attempts, error, retry_ms) VALUES (850, 'a@example.com', 'Waits', 'x', {recent}, 2, 'resend: 429', {later});
         INSERT INTO kumi_outbox (id, to_addr, subject, body, created_ms, sent_ms) VALUES (851, 'a@example.com', 'Went out', 'x', {recent}, {recent});
         UPDATE kumi_schedules SET last_job = 950, last_ms = {recent};"
    ))
    .unwrap();
    let state = |c: &mut Sqlite| {
        (
            text(
                c,
                "SELECT group_concat(id || ':' || attempts || ':' || coalesce(error, '') || ':' || coalesce(done_ms, 0) || ':' || run_at_ms, ' ') FROM (SELECT * FROM kumi_jobs ORDER BY id)",
            ),
            text(
                c,
                "SELECT group_concat(id || ':' || attempts || ':' || coalesce(error, '') || ':' || coalesce(sent_ms, 0) || ':' || coalesce(retry_ms, 0), ' ') FROM (SELECT * FROM kumi_outbox WHERE id >= 800 ORDER BY id)",
            ),
            text(c, "SELECT last_job || ':' || last_ms FROM kumi_schedules"),
        )
    };
    let before = state(&mut c);

    let cases: &[(&str, (&str, &str), u16, &str, &str)] = &[
        ("/_kumi/jobs/retry", ("id", "4040"), 404, "The queue has no job 4040.", "/_kumi/jobs"),
        ("/_kumi/jobs/delete", ("id", "4040"), 404, "The queue has no job 4040.", "/_kumi/jobs"),
        ("/_kumi/jobs/retry", ("id", "903"), 409, "Job 903 has finished, so it was not queued again.", "/_kumi/jobs"),
        ("/_kumi/jobs/delete", ("id", "903"), 409, "Job 903 has finished, so it was not deleted.", "/_kumi/jobs"),
        ("/_kumi/jobs/retry", ("id", "950"), 409, "it is waiting to run, with 2 of its 5 attempts used. So it was not queued again.", "/_kumi/jobs"),
        ("/_kumi/jobs/delete", ("id", "950"), 409, "it is waiting to run, with 2 of its 5 attempts used. So it was not deleted.", "/_kumi/jobs"),
        ("/_kumi/mail/retry", ("id", "4040"), 404, "The outbox has no message 4040.", "/_kumi/mail"),
        ("/_kumi/mail/retry", ("id", "851"), 409, "Message 851 has been sent, so it was not queued again.", "/_kumi/mail"),
        ("/_kumi/mail/retry", ("id", "850"), 409, "it is waiting to be sent, with 2 of its 5 attempts used.", "/_kumi/mail"),
        (
            "/_kumi/schedules/run",
            ("script", "billing/remind_overdue"),
            409,
            "billing/remind_overdue was not queued: its last run (job 950) is still waiting to run.",
            "/_kumi/jobs",
        ),
    ];
    for (path, field, status, says, back) in cases {
        let r = post(&s, path, &[*field]);
        assert_eq!(r.status, *status, "{path} {field:?}: {}", r.body);
        assert!(r.location().is_empty(), "{path} {field:?} redirects to {}", r.location());
        assert!(r.body.contains(says) && r.body.contains("Nothing was changed."), "{path} {field:?}: {}", r.body);
        assert!(r.body.contains(&format!("<a href=\"{back}\">Back to ")), "{path} {field:?}: {}", r.body);
    }
    assert_eq!(state(&mut c), before);
    // Nothing was audited: the table is made by the first change, and there was none.
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM sqlite_master WHERE name = 'kumi_audit'"), 0);
    // A form saved with nothing changed is not a change either, and is not shown in the colour of one.
    let same = get(&s, "/_kumi/data/row?t=customers&k.id=1&done=unchanged").body;
    assert!(same.contains("<p class=\"msg\">Nothing was changed") && !same.contains("msg ok"), "{same}");

    // A failed job that is run again starts over: its attempts and the error of those attempts
    // go together, and the audit trail keeps the error. (Another worker's claim keeps this
    // server's worker off the rows while they are looked at.)
    let now = now_ms();
    c.batch(&format!(
        "UPDATE kumi_jobs SET claimed_ms = {now}, claimed_by = 'elsewhere' WHERE id = 902;
         UPDATE kumi_outbox SET claimed_ms = {now}, claimed_by = 'elsewhere', retry_ms = {later} WHERE id = 801;"
    ))
    .unwrap();
    assert_eq!(post(&s, "/_kumi/jobs/retry", &[("id", "902")]).location(), "/_kumi/jobs?done=retried");
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_jobs WHERE id = 902 AND attempts = 0 AND error IS NULL AND done_ms IS NULL"), 1);
    let jobs = get(&s, "/_kumi/jobs").body;
    assert!(row_with(&jobs, "<td class=\"n\">902</td>").contains("<td class=\"w bad\"></td>") && !jobs.contains("gone for good"), "{jobs}");
    assert!(text(&mut c, "SELECT before_json FROM kumi_audit WHERE action = 'job.retry'").unwrap().contains("gone for good"));
    assert_eq!(post(&s, "/_kumi/mail/retry", &[("id", "801")]).location(), "/_kumi/mail?done=mail_retried");
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_outbox WHERE id = 801 AND attempts = 0 AND error IS NULL AND retry_ms IS NULL AND sent_ms IS NULL"), 1);
    let one = get(&s, "/_kumi/mail/view?id=801").body;
    assert!(one.contains("<span class=\"b warn\">waiting</span>") && !one.contains("Last error") && !one.contains("resend: 500"), "{one}");
    assert!(text(&mut c, "SELECT before_json FROM kumi_audit WHERE action = 'mail.retry'").unwrap().contains("resend: 500 from the service"));

    // A schedule whose last run failed and was then deleted here does not read "done".
    c.batch("UPDATE kumi_schedules SET last_job = 901").unwrap();
    assert!(row_with(&get(&s, "/_kumi/jobs").body, "daily 08:00").contains("<span class=\"b bad\">failed</span>"));
    assert_eq!(post(&s, "/_kumi/jobs/delete", &[("id", "901")]).location(), "/_kumi/jobs?done=job_deleted");
    let schedule = get(&s, "/_kumi/jobs").body;
    let schedule = row_with(&schedule, "daily 08:00");
    assert!(schedule.contains("not known") && schedule.contains("its queue row was deleted") && !schedule.contains("b ok"), "{schedule}");
}

#[test]
fn script_statistics_match_the_calls_made() {
    let s = start("calls", true, &[("KUMI_DASHBOARD", "role:admin"), ("KUMI_CALL_LOG", "1")]);
    let api = [ADA, ("accept", "application/json"), ("content-type", "application/json")];
    // A known set of calls: seven of one script, two of them errors; two of another, one an error.
    for _ in 0..5 {
        assert_eq!(request(&s, "GET", "/invoices/1", &api, "").status, 200);
    }
    for _ in 0..2 {
        assert_eq!(request(&s, "GET", "/invoices/3", &api, "").status, 404);
    }
    assert_eq!(request(&s, "POST", "/invoices/1/send", &api, "").status, 200);
    assert_eq!(request(&s, "POST", "/invoices/1/send", &api, "").status, 409);
    let mut c = db(&s);
    // Sending the invoice queued the job that emails it: a tenth call, of kind `job`.
    eventually("the calls are written", || int(&mut c, "SELECT COUNT(*) FROM kumi_calls") == 10);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_calls WHERE kind = 'http'"), 9);

    // The list: calls and errors over the last hour and the last day, with times beside them.
    let list = get(&s, "/_kumi/scripts").body;
    let show = row_with(&list, ">invoices/show</a>");
    assert!(show.contains("<span class=\"m\">GET /invoices/:id</span> <span class=\"b\">live</span>"), "{show}");
    assert_eq!(show.matches("<td class=\"n\">7</td><td class=\"n bad\">2</td><td class=\"n\">").count(), 2, "{show}");
    assert_eq!(show.matches(" µs</td>").count() + show.matches(" ms</td>").count(), 4, "{show}");
    let send = row_with(&list, ">invoices/send</a>");
    assert_eq!(send.matches("<td class=\"n\">2</td><td class=\"n bad\">1</td>").count(), 2, "{send}");
    let deliver = row_with(&list, ">billing/deliver_invoice</a>");
    assert_eq!(deliver.matches("<td class=\"n\">1</td><td class=\"n\">0</td>").count(), 2, "{deliver}");
    let void = row_with(&list, ">invoices/void</a>");
    assert_eq!(void.matches("<td class=\"n dim\">0</td><td class=\"n dim\">0</td><td class=\"n dim\">–</td><td class=\"n dim\">–</td>").count(), 2, "{void}");
    assert!(row_with(&list, ">billing/remind_overdue</a>").contains("job, <span class=\"m\">daily 08:00</span>"), "{list}");
    assert!(!list.contains("The call log is off"));

    // One script: the same numbers, and each call with status, error code, caller and duration.
    let one = get(&s, "/_kumi/scripts/view?s=invoices/show").body;
    assert_eq!(one.matches("<td class=\"n\">7</td><td class=\"n bad\">2</td>").count(), 2, "{one}");
    assert_eq!(one.matches("<span class=\"b ok\">200</span>").count(), 5, "{one}");
    assert_eq!(one.matches("<span class=\"b warn\">404</span></td><td class=\"m\">not_found</td><td class=\"n\">#1</td>").count(), 2, "{one}");
    let errors = get(&s, "/_kumi/scripts/view?s=invoices/show&errors=1").body;
    assert!(
        errors.matches("not_found").count() == 2
            && !errors.contains("<span class=\"b ok\">200</span>")
            && errors.contains("Showing calls that ended in an error."),
        "{errors}"
    );
    let send = get(&s, "/_kumi/scripts/view?s=invoices/send").body;
    assert!(
        send.contains("<span class=\"b warn\">409</span></td><td class=\"m\">not_a_draft</td>")
            && send.contains("<span class=\"m\">POST /invoices/:id/send</span>"),
        "{send}"
    );
    assert!(get(&s, "/_kumi/scripts/view?s=invoices/void").body.contains("No call of this script has been recorded yet."));
    // The overview adds them up. The dashboard's own pages are not script calls.
    let home = get(&s, "/_kumi/").body;
    assert!(
        home.contains("<b class=\"\">10</b><span>calls in the last hour</span>") && home.contains("<b class=\"bad\">3</b><span>errors in the last hour</span>"),
        "{home}"
    );
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_calls"), 10);
    drop(s);

    // With the call log off the pages say so, and how to turn it on.
    let s = start("calls-off", true, &[("KUMI_DASHBOARD", "role:admin")]);
    for path in ["/_kumi/scripts", "/_kumi/scripts/view?s=invoices/show"] {
        let body = get(&s, path).body;
        assert!(body.contains("The call log is off") && body.contains("KUMI_CALL_LOG=1") && !body.contains("Median"), "{path}:\n{body}");
    }
    assert!(get(&s, "/_kumi/").body.contains("<b class=\"dim\">off</b><span>call log</span>"));
}

#[test]
fn inline_cell_edit_updates_row_audits_and_pushes_live() {
    let s = start("inline-cell", true, &[("KUMI_DASHBOARD", "role:admin")]);
    let mut c = db(&s);

    // Table page renders editable cell markers and loads dash.js.
    let rows = get(&s, "/_kumi/data/rows?t=invoices").body;
    assert!(rows.contains("data-t=\"invoices\"") && rows.contains("data-col=\"note\"") && rows.contains("/_kumi/dash.js"), "{rows}");

    // Open a live SSE stream for invoice #1.
    let mut live = TcpStream::connect(&s.addr).unwrap();
    live.write_all(format!("GET /invoices/1 HTTP/1.1\r\nhost: {}\r\naccept: text/event-stream\r\nx-kumi-actor: 1:user\r\n\r\n", s.addr).as_bytes()).unwrap();
    live.set_read_timeout(Some(Duration::from_millis(1500))).unwrap();
    let mut buf = [0u8; 16384];
    let mut head = String::new();
    while let Ok(n) = live.read(&mut buf) {
        if n == 0 {
            break;
        }
        head.push_str(&String::from_utf8_lossy(&buf[..n]));
        if head.contains("event: open") || head.contains("retry:") {
            break;
        }
    }

    // Inline cell update commits, audits, returns JSON, and pushes the live page.
    let r = post(&s, "/_kumi/data/cell", &[("t", "invoices"), ("k.id", "1"), ("col", "note"), ("v", "Inline live update")]);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("\"ok\":true") && r.body.contains("\"display\":\"Inline live update\"") && r.body.contains("\"unchanged\":false"), "{}", r.body);
    assert_eq!(text(&mut c, "SELECT note FROM invoices WHERE id = 1").as_deref(), Some("Inline live update"));
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_audit WHERE action = 'update' AND tbl = 'invoices'"), 1);

    let mut pushed = String::new();
    while let Ok(n) = live.read(&mut buf) {
        if n == 0 {
            break;
        }
        pushed.push_str(&String::from_utf8_lossy(&buf[..n]));
        if pushed.contains("Inline live update") {
            break;
        }
    }
    assert!(pushed.contains("event: html") && pushed.contains("Inline live update"), "{pushed}");

    // Unchanged value does not write an extra audit row.
    let same = post(&s, "/_kumi/data/cell", &[("t", "invoices"), ("k.id", "1"), ("col", "note"), ("v", "Inline live update")]);
    assert_eq!(same.status, 200, "{}", same.body);
    assert!(same.body.contains("\"unchanged\":true"), "{}", same.body);
    assert_eq!(int(&mut c, "SELECT COUNT(*) FROM kumi_audit"), 1);

    // Refuses primary key edits, system tables, bad types, and CHECK constraint violations.
    let pk = post(&s, "/_kumi/data/cell", &[("t", "invoices"), ("k.id", "1"), ("col", "id"), ("v", "99")]);
    assert_eq!(pk.status, 400, "{}", pk.body);
    assert!(pk.body.contains("\"ok\":false"), "{}", pk.body);

    let sys = post(&s, "/_kumi/data/cell", &[("t", "kumi_jobs"), ("k.id", "901"), ("col", "error"), ("v", "x")]);
    assert_eq!(sys.status, 403, "{}", sys.body);

    let bad_int = post(&s, "/_kumi/data/cell", &[("t", "customers"), ("k.id", "1"), ("col", "owner_id"), ("v", "nope")]);
    assert_eq!(bad_int.status, 400, "{}", bad_int.body);

    let bad_chk = post(&s, "/_kumi/data/cell", &[("t", "invoices"), ("k.id", "1"), ("col", "status"), ("v", "bogus")]);
    assert_eq!(bad_chk.status, 422, "{}", bad_chk.body);
    assert!(bad_chk.body.contains("CHECK constraint"), "{}", bad_chk.body);
}
