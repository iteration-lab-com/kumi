//! `examples/starter`: the components an ordinary app starts with, together. Two things are
//! held. The example is exactly what `kumi init` makes with the arguments its README
//! gives, so it cannot fall behind the components; and it works as a whole: served, and
//! walked through over HTTP as a person would use it, from a sign-up to an admin's flag.
use crate::capkit;
use crate::pgkit;
use capkit::{Answer, JSON, Server};
use pgkit::{repo, tmp};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// The components the starter is made with, as its README says.
const WITH: &str = "accounts,teams,api-keys,audit-log,notifications,feature-flags";

/// Every file of a folder but kumi's own state and the README a person wrote: path to bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(at: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(at).unwrap().flatten() {
            let p = e.path();
            if e.file_name() == ".kumi" {
                continue;
            }
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                out.insert(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out.remove("README.md");
    out
}

fn copy(from: &Path, to: &Path) {
    for (path, bytes) in files(from) {
        let at = to.join(&path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }
}

#[test]
fn the_example_is_what_kumi_init_makes_today() {
    let parent = tmp("starter-made");
    std::fs::create_dir_all(&parent).unwrap();
    let out = Command::new(pgkit::kumi_bin()).args(["init", "starter", "--with", WITH]).current_dir(&parent).output().expect("run kumi");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("kumi init: ok"), "{said}");
    let (made, kept) = (files(&parent.join("starter")), files(&repo().join("examples/starter")));
    let fix = format!(
        "\n  fix: a component or `kumi init` changed, and the example did not follow. Make it again and commit it (its README.md is a person's and stays):\n    mv examples/starter/README.md /tmp/starter-README.md && rm -rf examples/starter\n    (cd examples && kumi init starter --with {WITH}) && rm -rf examples/starter/.kumi\n    mv /tmp/starter-README.md examples/starter/README.md"
    );
    let only = |a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>| a.keys().filter(|k| !b.contains_key(*k)).cloned().collect::<Vec<_>>();
    assert!(only(&made, &kept).is_empty(), "`kumi init` makes files the example lacks: {:?}{fix}", only(&made, &kept));
    assert!(only(&kept, &made).is_empty(), "the example has files `kumi init` no longer makes: {:?}{fix}", only(&kept, &made));
    let differ: Vec<&String> = made.iter().filter(|(path, bytes)| kept.get(*path) != Some(bytes)).map(|(path, _)| path).collect();
    assert!(differ.is_empty(), "the example's files are not what `kumi init` makes: {differ:?}{fix}");
    // What init says is left to do says each thing once.
    let left: Vec<&str> = said.lines().skip_while(|l| !l.starts_with("what is left to do")).skip(1).take_while(|l| !l.trim().is_empty()).collect();
    assert_eq!(left.iter().filter(|l| l.contains("set SITE")).count(), 1, "{said}");
    assert!(!left.iter().any(|l| l.contains("link to") || l.contains("Link to")), "init wrote the layout and still asks for links:\n{said}");
    assert!(!left.iter().any(|l| l.contains("kumi.toml")), "init wrote kumi.toml and still asks for lines in it:\n{said}");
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

/// The token of the newest mailed link to an address: what follows `marker` in the mail's text.
fn mailed_token(server: &Server, to: &str, marker: &str) -> String {
    let mail = server.sql_text(&format!("SELECT body FROM kumi_outbox WHERE to_addr = '{to}' AND body LIKE '%{marker}%' ORDER BY id DESC LIMIT 1"));
    mail.split(marker).nth(1).and_then(|rest| rest.split_whitespace().next()).unwrap_or_else(|| panic!("no link in: {mail}")).to_string()
}

fn field(body: &str, name: &str) -> String {
    body.split(&format!("\"{name}\":\"")).nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no {name} in {body}")).to_string()
}

#[test]
fn the_starter_is_walked_through_from_a_sign_up_to_an_admins_flag() {
    let dir = tmp("starter-walk");
    copy(&repo().join("examples/starter"), &dir);
    // Its whole suite, as it is committed.
    let (ok, out) = pgkit::kumi(&dir, &["test"]);
    assert!(ok && out.contains("kumi test: ok") && out.contains("42 scripts in 7 shards"), "{out}");
    let server = capkit::serve(&dir, "starter-walk", &[]);

    // A visitor: the home page, with the way in.
    let home = page(&server, "/", &[]);
    assert!(
        home.status == 200 && home.body.contains("href=\"/login\"") && home.body.contains("href=\"/signup\"") && !home.body.contains("For admins"),
        "{}",
        home.body
    );
    assert_eq!(page(&server, "/teams", &[]).header("location"), Some("/login"), "a signed-out browser is sent to the sign-in page");

    // Lin signs up, confirms her address with the mailed link, signs out and in again.
    let made = post(&server, "/signup", &[], r#"{"email": "lin@example.com", "name": "Lin", "password": "correct horse battery"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let token = mailed_token(&server, "lin@example.com", "/verify?token=");
    assert_eq!(post(&server, "/verify", &[], &format!(r#"{{"token": "{token}"}}"#)).status, 200);
    assert_eq!(post(&server, "/logout", &[("cookie", &made.cookie())], "{}").status, 200);
    let lin = post(&server, "/login", &[], r#"{"email": "lin@example.com", "password": "correct horse battery"}"#);
    assert_eq!(lin.status, 200, "{lin:?}");
    let lin = lin.cookie();
    let as_lin = [("cookie", lin.as_str())];
    let account = page(&server, "/account", &as_lin);
    assert!(account.body.contains("lin@example.com (confirmed)"), "{}", account.body);
    // The layout leads to every component's page for someone who is signed in.
    for href in ["/account", "/teams", "/api-keys", "/notifications"] {
        assert!(account.body.contains(&format!("href=\"{href}\"")), "the layout has no link to {href}:\n{}", account.body);
    }
    assert!(account.body.contains("action=\"/logout\""));

    // Someone signed in is not shown the way in.
    assert!(!account.body.contains("href=\"/login\"") && !account.body.contains("href=\"/signup\""), "{}", account.body);
    // The development rows of the seed file belong to the two development accounts: Lin is
    // the third account and finds no team and no notification waiting.
    assert_eq!(server.sql_int("SELECT id FROM users WHERE email = 'lin@example.com'"), 3);
    assert!(!page(&server, "/teams", &as_lin).body.contains("Example team"));
    let ada = post(&server, "/login", &[], r#"{"email": "ada@dev.example", "password": "kumi-demo"}"#);
    assert_eq!(ada.status, 200, "{ada:?}");
    let ada = ada.cookie();
    let as_ada = [("cookie", ada.as_str())];
    assert!(page(&server, "/teams", &as_ada).body.contains("Example team"));
    // Ada is the admin the development database starts with: the pages for admins are open
    // to her with no step by hand, and Grace, the other development account, is a user.
    assert!(page(&server, "/", &as_ada).body.contains("For admins"));
    assert_eq!(page(&server, "/audit", &as_ada).status, 200);
    assert_eq!(server.sql_int("SELECT COUNT(*) FROM users WHERE role = 'admin'"), 1);

    // She makes a team and invites Grace, who signs up, opens the mailed link and joins.
    let team = post(&server, "/teams", &as_lin, r#"{"name": "Billing"}"#);
    assert_eq!(team.status, 200, "{team:?}");
    let team = server.sql_int("SELECT id FROM teams WHERE name = 'Billing'");
    assert_eq!(post(&server, &format!("/teams/{team}/invitations"), &as_lin, r#"{"email": "grace@example.com"}"#).status, 200);
    let grace = post(&server, "/signup", &[], r#"{"email": "grace@example.com", "name": "Grace", "password": "another long password"}"#);
    assert_eq!(grace.status, 200, "{grace:?}");
    let grace = grace.cookie();
    let as_grace = [("cookie", grace.as_str())];
    assert_eq!(page(&server, &format!("/teams/{team}"), &as_grace).status, 404, "someone who has not joined saw the team");
    let invitation = mailed_token(&server, "grace@example.com", "/join-team?token=");
    assert!(page(&server, &format!("/join-team?token={invitation}"), &as_grace).body.contains("Billing"));
    assert_eq!(post(&server, "/join-team", &as_grace, &format!(r#"{{"token": "{invitation}"}}"#)).status, 200);
    let members = page(&server, &format!("/teams/{team}"), &as_grace);
    assert!(members.status == 200 && members.body.contains("owner") && members.body.contains("member"), "{}", members.body);
    assert_eq!(server.sql_int(&format!("SELECT COUNT(*) FROM team_members WHERE team_id = {team}")), 2);

    // An API key: made once, and then the caller for a script that knows nothing of keys.
    let key = field(&post(&server, "/api-keys", &as_lin, r#"{"name": "CI"}"#).body, "key");
    let bearer = format!("Bearer {key}");
    let who = post(&server, "/api/whoami", &[("authorization", &bearer)], "{}");
    assert_eq!((who.status, who.body.as_str()), (200, "{\"user_id\":3}"), "{who:?}");
    let teams = server.request("GET", "/teams", &[("accept", "application/json"), ("authorization", &bearer)], "");
    assert!(teams.status == 200 && teams.body.contains("Billing"), "{teams:?}");
    assert_eq!(
        server.request("GET", "/teams", &[("accept", "application/json"), ("authorization", "Bearer ek_00000000000000000000000000000000")], "").status,
        401
    );

    // An account that signs up is no admin: the admin pages are closed to Lin and to Grace, and
    // the home page shows none.
    assert_eq!(page(&server, "/audit", &as_lin).status, 403);
    assert_eq!(post(&server, "/admin/flags", &as_lin, r#"{"name": "new-checkout", "scope": "all", "enabled": true}"#).status, 403);
    assert!(!page(&server, "/", &as_lin).body.contains("For admins"));
    assert_eq!(page(&server, "/audit", &as_grace).status, 403);
    // An admin among those who signed up, as the README says: her row's role, and a new sign-in.
    rusqlite::Connection::open(&server.db).unwrap().execute("UPDATE users SET role = 'admin' WHERE email = 'lin@example.com'", []).unwrap();
    assert_eq!(page(&server, "/audit", &as_lin).status, 403, "a session got a role it was not given at sign-in");
    let admin = post(&server, "/login", &[], r#"{"email": "lin@example.com", "password": "correct horse battery"}"#).cookie();
    let as_admin = [("cookie", admin.as_str())];
    let home = page(&server, "/", &as_admin);
    assert!(home.body.contains("For admins") && home.body.contains("href=\"/audit\"") && home.body.contains("href=\"/admin/flags\""), "{}", home.body);

    // The audit log: she records a note and reads it back; Grace may do neither.
    assert_eq!(post(&server, "/audit", &as_grace, r#"{"action": "team.rename", "subject": "team:2"}"#).status, 403);
    assert_eq!(post(&server, "/audit", &as_admin, r#"{"action": "team.rename", "subject": "team:2", "detail": "Billing <was> Finance"}"#).status, 200);
    let log = page(&server, "/audit", &as_admin);
    assert!(
        log.status == 200 && log.body.contains("team.rename") && log.body.contains("Billing &lt;was&gt; Finance") && log.body.contains("user 3"),
        "{}",
        log.body
    );

    // A notification for Grace: her list has it, Lin's does not.
    assert_eq!(
        post(&server, "/notifications", &as_admin, r#"{"user_id": 4, "kind": "team.joined", "title": "You joined Billing", "link": "/teams"}"#).status,
        200
    );
    assert!(page(&server, "/notifications", &as_grace).body.contains("You joined Billing"));
    assert!(!page(&server, "/notifications", &as_lin).body.contains("You joined Billing"));

    // A flag: off until the admin turns it on, then on for Grace at once, with no restart.
    let check = |who: &[(&str, &str)]| server.request("GET", "/flags/new-checkout", &[&[("accept", "application/json")], who].concat(), "").body;
    assert_eq!(check(&as_grace), "{\"name\":\"new-checkout\",\"on\":false}");
    assert_eq!(post(&server, "/admin/flags", &as_admin, r#"{"name": "new-checkout", "scope": "all", "enabled": true}"#).status, 200);
    pgkit::eventually("the flag is in effect", 10, || check(&as_grace) == "{\"name\":\"new-checkout\",\"on\":true}", || check(&as_grace));
}
