use crate::pgkit;
use pgkit::*;
use std::path::Path;

fn ok(dir: &Path, args: &[&str]) -> String {
    let (pass, out) = kumi(dir, args);
    assert!(pass, "{args:?}: {out}");
    out
}
fn rejects(dir: &Path, terms: &[&str]) {
    let (pass, out) = kumi(dir, &["check", "--no-compile"]);
    assert!(!pass && terms.iter().all(|s| out.contains(s)), "expected {terms:?}: {out}");
}
fn base(tag: &str) -> std::path::PathBuf {
    let dir = tmp(tag);
    write(&dir, "kumi.toml", "name = \"directory\"\n");
    write(&dir, "schema.sql", "CREATE TABLE people (id BIGINT PRIMARY KEY NOT NULL, label TEXT NOT NULL UNIQUE);");
    dir
}
fn commit(dir: &Path) {
    for args in [&["init", "-q"][..], &["add", "."], &["commit", "-qm", "base"]] {
        let out = tool("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}
const QUERIES: &str = r#"[query.by_id]
sql = "SELECT label FROM people WHERE id IN (:ids)"
args = {ids="list:int"}
returns = "many"
row_type = "PersonRow"

[query.by_label]
sql = "SELECT label FROM people WHERE label IN (:labels)"
args = {labels="list:text"}
returns = "many"
row_type = "PersonRow"

[query.unused]
sql = "SELECT count(*) FROM people"
returns = "scalar:int"
allow_scan = true
"#;
const SPEC: &str = r#"kind="action"
route="POST /find"
actor="public"
use_queries=["by_id","by_label"]
[input]
ids={type="list:int",max_items=10}
labels={type="list:text",max_items=10,max=40}
[output]
count="int"
[effects]
read=["people"]
[[example]]
name="arrays"
seed="""INSERT INTO people VALUES (4000000000,'NULL'),(2,'a,b'),(3,'a"b'),(4,'a\\b');"""
input={ids=[4000000000,2,2],labels=['NULL','a,b','a"b','a\b']}
ok={count=6}
[[example]]
name="empty"
input={ids=[],labels=[]}
ok={count=0}
"#;
const BODY: &str = r#"pub fn run(cx:&mut Cx,input:Input)->Result<Output,Error>{
    let a: Vec<PersonRow> = cx.db.by_id(&input.ids)?;
    let b: Vec<PersonRow> = cx.db.by_label(&input.labels)?;
    Ok(Output { count: a.len() as i64 + b.len() as i64 })
}"#;
fn arrays(dir: &Path) {
    write(dir, "scripts/people/queries.toml", &QUERIES.replace("id IN (:ids)", "id = ANY(:ids)").replace("label IN (:labels)", "label = aNy ( :labels )"));
    script(dir, "people/find", SPEC, BODY);
}
#[test]
fn postgres_arrays_in_both_engines() {
    let Some(pg) = Pg::start("array-dx") else { return };
    let dir = base("array-dx");
    write(&dir, "kumi.toml", "name=\"directory\"\ndatabase=\"postgres\"\n");
    arrays(&dir);
    for args in [&["check"][..], &["test", "--quick"], &["test"], &["engines", "--json"], &["verify", "--runs", "1", "--steps", "2", "--json"]] {
        let (pass, out) = pg.kumi(&dir, args);
        assert!(pass, "{args:?}: {out}");
        if args[0] == "engines" {
            assert!(out.contains("\"scripts_identical\":1"), "{out}");
        }
        if args[0] == "verify" {
            assert!(out.contains("\"calls\":2"), "{out}");
        }
    }
    write(&dir, "schema.sql", "CREATE TABLE people (id BIGINT PRIMARY KEY NOT NULL, label TEXT NOT NULL);");
    let (pass, out) = pg.kumi(&dir, &["check", "--no-compile"]);
    assert!(!pass && out.contains("E106") && out.contains("by_label"), "{out}");
}
#[test]
fn query_diagnostics() {
    let dir = base("query-errors");
    arrays(&dir);
    rejects(&dir, &["E120", "IN (:ids)"]);
    for (spec, code) in [(SPEC.replace("by_id", "missing"), "E003"), (SPEC.replace("by_label", "by_id"), "E002"), (format!("{SPEC}\n{QUERIES}"), "E002")] {
        script(&dir, "people/find", &spec, BODY);
        rejects(&dir, &[code, "use_queries"]);
    }
    script(&dir, "other/find", &SPEC.replace("/find", "/other"), BODY);
    rejects(&dir, &["E003", "scripts/other/queries.toml"]);
}
fn ping(dir: &Path) {
    script(
        dir,
        "people/ping",
        r#"kind="action"
route="POST /ping"
actor="public"
[output]
n="int"
[[example]]
name="ping"
ok={n=1}
"#,
        "pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> { Ok(Output { n: 1 }) }",
    );
}
#[test]
fn shard_queries_select_only_importers() {
    let dir = base("query-users");
    let file = "scripts/people/queries.toml";
    write(&dir, file, QUERIES);
    script(&dir, "people/find", SPEC, BODY);
    script(&dir, "people/search", &SPEC.replace("/find", "/search"), BODY);
    ping(&dir);
    commit(&dir);
    for args in [&["test", "--quick"][..], &["test"], &["verify", "--runs", "1", "--steps", "2"]] {
        ok(&dir, args);
    }
    let show = ok(&dir, &["show", "people/find"]);
    assert!(show.contains("PersonRow") && !show.contains("unused"), "{show}");
    let graph = ok(&dir, &["graph", "--json"]);
    assert!(graph.contains("uses_query") && graph.contains(file), "{graph}");
    assert!(ok(&dir, &["impact", "people/find"]).contains(file));
    let impact = ok(&dir, &["impact", file, "--json"]);
    assert!(impact.contains("people/find") && impact.contains("people/search") && !impact.contains("people/ping"), "{impact}");
    write(&dir, file, &QUERIES.replace("id IN", "id > 0 AND id IN"));
    let out = ok(&dir, &["test", "--affected", "--quick", "--json"]);
    let line = out.lines().find(|l| l.contains("\"event\":\"affected\"")).unwrap();
    assert!(line.contains("people/find") && line.contains("people/search") && !line.contains("people/ping"), "{line}");
}
#[test]
fn error_includes_render_and_track_nested_dependencies() {
    let dir = base("error-parts");
    ping(&dir);
    write(&dir, "layouts/error.html", r#"{% if status == 404 %}Oops{% end %}{% include "partials/frame.html" %}"#);
    write(&dir, "partials/frame.html", r#"<h1>{{ status }}</h1>{% include "detail.html" %}"#);
    let file = "partials/detail.html";
    write(&dir, file, "<p>{{ message }}</p>");
    commit(&dir);
    let server = Server::start(&build_plain(&dir), dir.join("db").to_str().unwrap(), "error-parts", &[]).unwrap();
    let (status, _, body) = request(&server.addr, "GET", "/missing", &[("accept", "text/html")], "");
    assert!(status == 404 && body.contains("Oops<h1>404</h1><p>") && !body.contains("{%"), "{body}");
    let impact = ok(&dir, &["impact", "partial:frame", "--json"]);
    assert!(impact.contains("layout:error") && impact.contains("people/ping"), "{impact}");
    write(&dir, file, "{{ message }}!");
    let out = ok(&dir, &["check", "--affected", "--no-compile", "--json"]);
    assert!(out.lines().any(|l| l.contains("\"event\":\"affected\"") && l.contains("people/ping")), "{out}");
    for (bad, term) in [(r#"{% include "missing.html" %}"#, "missing.html"), (r#"{% include "frame.html" %}"#, "cycle"), ("{{ actor }}", "actor")] {
        write(&dir, file, bad);
        rejects(&dir, &["E020", term]);
    }
}
const HTTP: &str = r#"kind="action"
actor="public"
route="POST /send"
[output]
status="int"
[effects]
env=["TARGET_URL"]
http=["env:WEBHOOK_HOSTS", {host="redirect.example.org", follow_redirects=true}]
[[example]]
name="one listed host"
env={WEBHOOK_HOSTS="other.example.org, HOOK.example.org",TARGET_URL="https://hook.example.org/send"}
http=[{status=202}]
http_sent=1
ok={status=202}
[[example]]
name="do not follow a listed host"
env={WEBHOOK_HOSTS="hook.example.org",TARGET_URL="https://hook.example.org/send"}
http=[{status=302,headers={location="https://redirect.example.org/"}}]
ok={status=302}
[[example]]
name="do not redirect into a list"
env={WEBHOOK_HOSTS="hook.example.org",TARGET_URL="https://redirect.example.org/"}
http=[{status=302,headers={location="https://hook.example.org/"}}]
ok={status=0}
"#;
const SEND: &str = r#"pub fn run(cx:&mut Cx,_input:Input)->Result<Output,Error>{
    let Some(url) = cx.env.get("TARGET_URL") else { return Ok(Output {status:0}); };
    let answer = cx.http.get(url);
    Ok(Output {status:answer.status})
}"#;
#[test]
fn public_hosts_are_exact_https_only_and_fail_closed() {
    let dir = base("public-hosts");
    script(&dir, "hooks/send", HTTP, SEND);
    for args in [&["test", "--quick"][..], &["test"], &["engines", "--json"]] {
        let out = ok(&dir, args);
        if args[0] == "engines" {
            assert!(out.contains("\"scripts_identical\":1"), "{out}");
        }
    }
    let bin = build_plain(&dir);
    let db = dir.join("db");
    let good = "https://hook.example.org/path";
    for (hosts, url, allowed) in [
        ("other.example.org, HOOK.example.org", good, true),
        ("", good, false),
        ("*.example.org", good, false),
        ("hook.example.org", "https://hook.example.org.invalid/", false),
        ("hook.example.org", "http://hook.example.org/", false),
        ("hook.example.org", "ftp://hook.example.org/", false),
        ("localhost", "http://localhost/", false),
        ("127.0.0.1", "https://127.0.0.1/", false),
        ("169.254.169.254", "https://169.254.169.254/", false),
        ("100.100.100.200", "https://100.100.100.200/", false),
    ] {
        let server = Server::start(&bin, db.to_str().unwrap(), "public-hosts", &[("TARGET_URL", url), ("WEBHOOK_HOSTS", hosts), ("KUMI_HTTP", "off")]).unwrap();
        let (status, _, body) = request(&server.addr, "POST", "/send", &[JSON], "{}");
        assert_eq!(status == 200 && body.contains("\"status\":200"), allowed, "{hosts} {url}: {status} {body}");
    }
    for bad in ["env:KUMI_HTTP", "env:", "env:lower"] {
        script(&dir, "hooks/send", &HTTP.replace("env:WEBHOOK_HOSTS", bad), SEND);
        rejects(&dir, &["E041"]);
    }
}
#[test]
fn private_and_metadata_dns_answers() {
    use kumi_rt::outbound::inside_address;
    for ip in [
        "127.1.2.3",
        "10.1.2.3",
        "172.31.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "168.63.129.16",
        "100.64.0.1",
        "0.1.2.3",
        "224.0.0.1",
        "::",
        "::1",
        "fc00::1",
        "fd00:ec2::254",
        "fe80::1",
        "ff02::1",
        "::ffff:169.254.169.254",
    ] {
        assert!(inside_address(ip.parse().unwrap()), "{ip}");
    }
}
