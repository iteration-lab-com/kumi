//! Rate limits (`limit = "10/minute per actor"` on a script): what `kumi check` says, and
//! the example app refusing calls over its limits. The counting itself, by the call's
//! clock, is tested in `kumi-rt/src/ratelimit.rs`.
use crate::capkit;
use capkit::*;

const SPEC: &str = r#"kind = "action"
route = "POST /notes"
actor = "ACTOR"
LIMIT

[input]
body = { type = "text", max = 100 }

[output]
id = "int"

[effects]
write = ["notes"]

[query.insert]
sql = "INSERT INTO notes (owner_id, body) VALUES (:owner_id, :body)"
args = { owner_id = "int", body = "text" }
returns = "id"

[[example]]
name = "adds a note"
ACTOR_LINE
input = { body = "hello" }
ok = { id = 1 }
"#;

fn notes(name: &str, actor: &str, limit: &str) -> std::path::PathBuf {
    let (owner, actor_line) = if actor == "public" { ("cx.actor.as_ref().map_or(0, |a| a.id)", "actor = { id = 1 }") } else { ("cx.actor.id", "") };
    app(
        name,
        &[
            ("scripts/notes/add/spec.toml", &SPEC.replace("ACTOR_LINE", actor_line).replace("ACTOR", actor).replace("LIMIT", limit)),
            (
                "scripts/notes/add/body.rs",
                &format!(
                    "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {{\n    let id = cx.db.insert({owner}, &input.body)?;\n    Ok(Output {{ id }})\n}}\n"
                ),
            ),
        ],
    )
}

#[test]
fn what_the_check_says_about_a_limit() {
    for (actor, limit, needle, fix) in [
        (
            "user",
            "limit = \"10 per minute\"",
            "cannot read limit `10 per minute`: `minute` is not something to count by",
            "fix: write limit = \"<calls>/<second|minute|hour|day> per actor|address|key|input.<field>\"",
        ),
        (
            "user",
            "limit = \"10/minute\"",
            "cannot read limit `10/minute`: it has no ` per actor`, ` per address`, ` per key` or ` per input.<field>`",
            "for example limit = \"10/minute per actor\"",
        ),
        ("user", "limit = \"10/week per actor\"", "`week` is not a time this knows", "<second|minute|hour|day>"),
        ("user", "limit = \"0/minute per actor\"", "a whole number from 1 to 1,000,000", "fix: write limit"),
        (
            "public",
            "limit = \"10/minute per actor\"",
            "counts per actor, but this script is public",
            "fix: count by where the request comes from: limit = \"10/minute per address\"",
        ),
    ] {
        let dir = notes("limit-bad", actor, limit);
        let (ok, out) = kumi(&dir, &["check"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!ok && out.contains("error[E043] scripts/notes/add/spec.toml") && out.contains(needle) && out.contains(fix), "{limit}: {out}");
    }
    // A job is not called by anyone.
    let job = "kind = \"job\"\nlimit = \"1/minute per address\"\n\n[input]\n\n[output]\n\n[effects]\n\n[[example]]\nname = \"runs\"\ninput = {}\nok = {}\n";
    let dir = app(
        "limit-job",
        &[
            ("scripts/notes/sweep/spec.toml", job),
            (
                "scripts/notes/sweep/body.rs",
                "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = (cx, input);\n    Ok(Output {})\n}\n",
            ),
        ],
    );
    let (ok, out) = kumi(&dir, &["check"]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok && out.contains("error[E043] scripts/notes/sweep/spec.toml: a job cannot have a limit"), "{out}");
    // A limit that can be read changes nothing about the script's tests, and `show` says it.
    for (actor, limit) in
        [("user", "limit = \"10/minute per actor\""), ("user", "limit = \"3/second per address\""), ("public", "limit = \"100/day per address\"")]
    {
        let dir = notes("limit-ok", actor, limit);
        let (ok, out) = kumi(&dir, &["test"]);
        assert!(ok && out.contains("2 tests passed"), "{limit}: {out}");
        let (_, shown) = kumi(&dir, &["show", "notes/add"]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            shown.contains(&format!("// limit: {}", limit.trim_start_matches("limit = ").trim_matches('"'))) && shown.contains("429 `rate_limited`"),
            "{shown}"
        );
    }
}

/// A minute of the wall clock is the window: do not start counting in its last seconds.
fn not_at_the_end_of_a_minute() {
    let into = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 % 60_000;
    if into > 50_000 {
        std::thread::sleep(std::time::Duration::from_millis(60_200 - into));
    }
}

#[test]
fn calls_over_a_limit_are_answered_429_before_the_script_runs() {
    let s = serve_example("limits", &[]);
    not_at_the_end_of_a_minute();
    // `auth/signup` allows 10 a minute from one address. Calls that break an input rule count too.
    let signup = |headers: &[(&str, &str)]| s.request("POST", "/signup", headers, r#"{"email":"x@example.com","name":"X","password":"short"}"#);
    for n in 0..10 {
        assert_eq!(signup(&[JSON]).status, 422, "call {n}");
    }
    let over = signup(&[JSON]);
    assert!(over.status == 429 && over.body.contains("\"error\":\"rate_limited\"") && over.body.contains("Too many requests"), "{} {}", over.head, over.body);
    let wait: i64 = over.header("retry-after").expect("Retry-After").parse().unwrap();
    assert!((1..=60).contains(&wait), "{wait}");
    // A browser gets the error page, with the same status.
    let page = signup(&[("content-type", "application/x-www-form-urlencoded"), ("accept", "text/html")]);
    assert!(page.status == 429 && page.header("content-type").is_some_and(|c| c.starts_with("text/html")), "{}", page.head);
    // Nothing of the refused calls ran: no account was made, and none of the ten either.
    assert_eq!(s.sql_int("SELECT COUNT(*) FROM users"), 3);
    // The count is per address. The test's own connection comes from this machine, so a proxy
    // here is believed about who it forwards for: another address has a count of its own.
    assert_eq!(signup(&[JSON, ("x-forwarded-for", "203.0.113.7")]).status, 422);
    assert_eq!(signup(&[JSON, ("x-forwarded-for", "198.51.100.1, 203.0.113.7")]).status, 422);
    assert_eq!(signup(&[JSON]).status, 429);
    // Other scripts are not touched by this one's count.
    assert_eq!(s.request("GET", "/login", &[], "").status, 200);

    // `auth/change_password` allows 10 a minute per signed-in caller.
    not_at_the_end_of_a_minute();
    let change = |actor: &str| s.request("POST", "/account/password", &[JSON, ("x-kumi-actor", actor)], r#"{"current":"not it","new":"long enough"}"#);
    for n in 0..10 {
        assert_eq!(change("1:user").status, 422, "call {n}");
    }
    let over = change("1:user");
    assert!(over.status == 429 && over.header("retry-after").is_some(), "{}", over.head);
    // Another caller has a count of their own, wherever they come from.
    assert_eq!(change("2:user").status, 422);
    // Nobody signed in: the script's own 401, however often, and nothing to count.
    for _ in 0..12 {
        assert_eq!(s.request("POST", "/account/password", &[JSON], r#"{"current":"x","new":"long enough"}"#).status, 401);
    }
}

#[test]
fn the_limits_can_be_switched_off_for_a_load_test() {
    let s = serve_example("limits-off", &[("KUMI_RATE_LIMITS", "off")]);
    for n in 0..12 {
        let r = s.request("POST", "/signup", &[JSON], r#"{"email":"x@example.com","name":"X","password":"short"}"#);
        assert_eq!(r.status, 422, "call {n}");
    }
    let out = start_example_expecting_failure("limits-bad", &[("KUMI_RATE_LIMITS", "sometimes")]);
    assert!(out.contains("KUMI_RATE_LIMITS=sometimes is not a setting this server knows"), "{out}");
}

#[test]
fn allow_ips_allow_header_and_db_store_work_over_http() {
    // 1. Trusted CIDR allow-list exempts matching forwarded crawler IP while still limiting others.
    let s = serve_example(
        "limits-allow",
        &[("KUMI_RATELIMIT_STORE", "db"), ("KUMI_RATELIMIT_ALLOW_IPS", "66.249.64.0/19"), ("KUMI_RATELIMIT_ALLOW_HEADER", "x-verified-bot: ok")],
    );
    not_at_the_end_of_a_minute();
    let payload = r#"{"email":"x@example.com","name":"X","password":"short"}"#;
    // Allowed crawler IP bypasses the 10/minute signup limit completely.
    for n in 0..12 {
        let r = s.request("POST", "/signup", &[JSON, ("x-forwarded-for", "66.249.66.10")], payload);
        assert_eq!(r.status, 422, "allowed crawler IP call {n}");
    }
    // Trusted header bypasses the limit for an otherwise non-allowlisted IP.
    for n in 0..12 {
        let r = s.request("POST", "/signup", &[JSON, ("x-forwarded-for", "198.51.100.7"), ("x-verified-bot", "ok")], payload);
        assert_eq!(r.status, 422, "allowed header call {n}");
    }
    // Regular IP without the header hits the DB-backed 10/minute limit on call 11.
    for n in 0..10 {
        let r = s.request("POST", "/signup", &[JSON, ("x-forwarded-for", "198.51.100.8")], payload);
        assert_eq!(r.status, 422, "regular IP call {n}");
    }
    let over = s.request("POST", "/signup", &[JSON, ("x-forwarded-for", "198.51.100.8")], payload);
    assert_eq!(over.status, 429, "regular IP should be rate limited via DB store: {}", over.head);

    // 2. Invalid env values are refused cleanly at startup.
    let bad_store = start_example_expecting_failure("limits-bad-store", &[("KUMI_RATELIMIT_STORE", "redis")]);
    assert!(bad_store.contains("KUMI_RATELIMIT_STORE=redis"), "{bad_store}");
    let bad_cidr = start_example_expecting_failure("limits-bad-cidr", &[("KUMI_RATELIMIT_ALLOW_IPS", "999.0.0.1/24")]);
    assert!(bad_cidr.contains("KUMI_RATELIMIT_ALLOW_IPS"), "{bad_cidr}");
}
