//! `kumi init <name> --with <components>`: a new app that starts with ready-made modules.
//! What is held here: the app it leaves passes its whole suite and serves at once, with a
//! layout, a home page and each named component added as `kumi add` adds it (`accounts`
//! first, whatever the order given); the commands it prints as next exist and work; and a
//! name it cannot add is said before anything is written.
use crate::capkit;
use crate::pgkit;
use capkit::JSON;
use pgkit::tmp;
use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(pgkit::kumi_bin()).args(args).current_dir(dir).output().expect("run kumi");
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn a_new_app_starts_with_the_components_it_names_and_runs_at_once() {
    let parent = tmp("init-with");
    std::fs::create_dir_all(&parent).unwrap();
    let (ok, said) = run(&parent, &["init", "shop", "--with", "teams, accounts"]);
    assert!(ok, "{said}");
    assert!(said.contains("created shop/ (kumi.toml, schema.sql, seed.sql, AGENTS.md, layouts/main.html, scripts/home/index, .gitignore)"), "{said}");
    // `accounts` first: it brings the users table.
    let (accounts, teams) = (said.find("kumi add: ok · `accounts`").expect(&said), said.find("kumi add: ok · `teams`").expect(&said));
    assert!(accounts < teams, "{said}");
    assert!(said.contains("kumi init: ok · `shop` starts with accounts, teams"), "{said}");
    let app = parent.join("shop");
    for file in
        ["kumi.toml", "components.lock", "components/accounts/README.md", "components/teams/README.md", "scripts/accounts/login/spec.toml", "layouts/main.html"]
    {
        assert!(app.join(file).exists(), "no {file}");
    }
    let toml = std::fs::read_to_string(app.join("kumi.toml")).unwrap();
    assert!(toml.contains("login = \"/login\"") && toml.contains("seed = \"seed.sql\""), "{toml}");

    // The commands it prints as next, as printed.
    let steps: Vec<&str> = said
        .lines()
        .skip_while(|l| !l.starts_with("kumi init: ok"))
        .filter(|l| l.starts_with("  kumi "))
        .map(|l| l.split('#').next().unwrap().trim())
        .collect();
    assert_eq!(steps, ["kumi serve", "kumi test", "kumi new notes/add"], "{said}");
    let (ok, out) = run(&app, &["test"]);
    assert!(ok && out.contains("kumi test: ok") && out.contains("25 scripts in 3 shards"), "{out}");
    let (ok, out) = run(&app, &["new", "notes/add"]);
    assert!(ok, "{out}");
    let (ok, out) = run(&app, &["test"]);
    assert!(ok && out.contains("26 scripts in 4 shards"), "{out}");
    let (ok, status) = run(&app, &["component", "status"]);
    assert!(ok && status.matches("0 changed in the app · 0 removed").count() == 2, "{status}");

    // And it serves: the home page, a sign-up, and the page that knows who signed up.
    let server = capkit::serve(&app, "init-with", &[]);
    let home = server.request("GET", "/", &[("accept", "text/html")], "");
    assert!(home.status == 200 && home.body.contains("<h1>shop</h1>") && home.body.contains("href=\"/signup\""), "{}", home.body);
    let made = server.request("POST", "/signup", &[JSON], r#"{"email": "lin@example.com", "name": "Lin", "password": "correct horse battery"}"#);
    assert_eq!(made.status, 200, "{made:?}");
    let home = server.request("GET", "/", &[("accept", "text/html"), ("cookie", &made.cookie())], "");
    assert!(home.body.contains("You are signed in.") && home.body.contains("action=\"/logout\""), "{}", home.body);
    let team = server.request("POST", "/teams", &[JSON, ("cookie", &made.cookie())], r#"{"name": "Billing"}"#);
    assert_eq!(team.status, 200, "{team:?}");
}

#[test]
fn a_name_it_cannot_add_is_said_before_anything_is_written() {
    let parent = tmp("init-with-refused");
    std::fs::create_dir_all(&parent).unwrap();
    // Not a component, with the ones there are.
    let (ok, out) = run(&parent, &["init", "shop", "--with", "accounts,nope"]);
    assert!(!ok && out.contains("`nope` is not a component this kumi carries") && out.contains("accounts") && out.contains("teams"), "{out}");
    // One that is made for a table of the app: a new app has none to name.
    let (ok, out) = run(&parent, &["init", "shop", "--with", "accounts,admin"]);
    assert!(!ok && out.contains("`admin` is made for a table of the app") && out.contains("kumi add admin --set"), "{out}");
    let (ok, out) = run(&parent, &["init", "shop", "--with", ","]);
    assert!(!ok && out.contains("--with names no component"), "{out}");
    assert!(!parent.join("shop").exists(), "a refused init left a folder");
    // Without --with it is the empty app it always was.
    let (ok, out) = run(&parent, &["init", "shop"]);
    assert!(ok && out.contains("created shop/ (kumi.toml, schema.sql, AGENTS.md, .gitignore)") && !parent.join("shop/layouts").exists(), "{out}");
}

#[test]
fn component_list_add_status_and_remove_lifecycle_works() {
    let parent = tmp("component-lifecycle");
    std::fs::create_dir_all(&parent).unwrap();
    let (ok, out) = run(&parent, &["init", "desk", "--with", "accounts"]);
    assert!(ok, "{out}");
    let app = parent.join("desk");

    // `kumi component list --json` works inside an app.
    let (ok, out) = run(&app, &["component", "list", "--json"]);
    assert!(ok && out.contains("\"audit-log\""), "{out}");

    // `kumi component add <name>` adds a component just like `kumi add <name>`.
    let (ok, out) = run(&app, &["component", "add", "audit-log"]);
    assert!(ok && out.contains("kumi add: ok · `audit-log`"), "{out}");
    assert!(app.join("components/audit-log/README.md").is_file());

    // `kumi component status` sees both components cleanly.
    let (ok, out) = run(&app, &["component", "status"]);
    assert!(ok && out.contains("accounts") && out.contains("audit-log"), "{out}");

    // `kumi component remove --dry-run` previews without deleting files.
    let (ok, out) = run(&app, &["component", "remove", "audit-log", "--dry-run"]);
    assert!(ok && out.contains("dry run") && app.join("components/audit-log/README.md").is_file(), "{out}");

    // `kumi component remove` deletes the component's files, reference copy, and lock entry,
    // leaving the remaining app passing `kumi test`.
    let (ok, out) = run(&app, &["component", "remove", "audit-log"]);
    assert!(ok && out.contains("kumi component remove: ok · removed `audit-log`"), "{out}");
    assert!(!app.join("components/audit-log").exists());
    let (ok, out) = run(&app, &["test"]);
    assert!(ok && out.contains("kumi test: ok"), "{out}");
}
