//! Ending a user's sessions while that user (or someone with their password) signs in.
//!
//! A call that ends sessions takes time: a change of password checks the old one first, and
//! that is slow on purpose. A sign-in that begins while it runs still sees the old password.
//! Its session must end with the others. It did not: sessions were ended as of the moment
//! the call began, and the sign-in began after that.
//!
//!   cargo test -p kumi --test review3_sessions -- --nocapture
use crate::pgkit;
use pgkit::*;
use std::time::{Duration, Instant};

const LOGIN: &str = r#"kind = "action"
route = "POST /login"
actor = "public"

[input]
id = { type = "int", min = 1 }

[output]
id = "int"

[effects]
session = true

[[example]]
name = "signs in"
anonymous = true
input = { id = 1 }
ok = { id = 1 }
session = "signed_in"
"#;

const ME: &str = r#"kind = "action"
route = "POST /me"
actor = "user"

[input]

[output]
id = "int"

[[example]]
name = "says who is calling"
actor = { id = 7, role = "user" }
input = {}
ok = { id = 7 }
"#;

/// What a change of password does, with the slow part played by a query: end every session
/// of the caller, and begin a new one for this device.
const ROTATE: &str = r#"kind = "action"
route = "POST /rotate"
actor = "user"

[input]

[output]
id = "int"

[effects]
read = ["notes"]
session = true

[query.slow]
sql = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 500000 * (SELECT COUNT(*) FROM notes)) SELECT COUNT(*) FROM c"
returns = "scalar:int"
allow_scan = true

[[example]]
name = "ends the caller's sessions and begins one"
actor = { id = 7, role = "user" }
input = {}
ok = { id = 7 }
session = "signed_in"
"#;

fn cookie_of(head: &str) -> String {
    let line = head
        .lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
        .find(|l| !l.contains("Max-Age=0"))
        .unwrap_or_else(|| panic!("no session cookie in:\n{head}"));
    line.split_once(':').unwrap().1.split(';').next().unwrap().trim().to_string()
}

const JSON: [(&str, &str); 2] = [("content-type", "application/json"), ("accept", "application/json")];

fn login(addr: &str, id: i64) -> String {
    let (status, head, body) = request(addr, "POST", "/login", &JSON, &format!("{{\"id\":{id}}}"));
    assert_eq!(status, 200, "{body}");
    cookie_of(&head)
}

fn me(addr: &str, cookie: &str) -> u16 {
    request(addr, "POST", "/me", &[JSON[0], JSON[1], ("cookie", cookie)], "{}").0
}

#[test]
fn a_session_begun_while_a_call_ends_that_users_sessions_is_ended_too() {
    let dir = tmp("r3-sessions");
    write(&dir, "kumi.toml", "name = \"rotate\"\nseed = \"seed.sql\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY);\n");
    // Twelve notes: the slow query counts to six million, most of a second.
    write(&dir, "seed.sql", "INSERT INTO notes (id) VALUES (1), (2), (3), (4), (5), (6), (7), (8), (9), (10), (11), (12);\n");
    script(
        &dir,
        "auth/login",
        LOGIN,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    cx.session.sign_in(input.id, \"user\");\n    Ok(Output { id: input.id })\n}\n",
    );
    script(
        &dir,
        "auth/me",
        ME,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { id: cx.actor.id })\n}\n",
    );
    script(
        &dir,
        "auth/rotate",
        ROTATE,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    cx.db.slow()?;\n    cx.session.end_all(cx.actor.id);\n    cx.session.sign_in(cx.actor.id, \"user\");\n    Ok(Output { id: cx.actor.id })\n}\n",
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let binary = build_plain(&dir);
    let db = tmp("r3-sessions.db");
    let seed = dir.join("seed.sql");
    let s = Server::start(&binary, db.to_str().unwrap(), "r3-sessions", &[("KUMI_SEED", seed.to_str().unwrap())]).unwrap();
    let addr = s.addr.clone();
    for attempt in 0.. {
        assert!(attempt < 5, "a sign-in never fell inside the call that ends the sessions");
        let user = 7 + attempt;
        let old = login(&addr, user);
        let other = login(&addr, 99);
        assert_eq!((me(&addr, &old), me(&addr, &other)), (200, 200));
        let began = Instant::now();
        let rotating = {
            let (addr, old) = (addr.clone(), old.clone());
            std::thread::spawn(move || {
                let (status, head, body) = request(&addr, "POST", "/rotate", &[JSON[0], JSON[1], ("cookie", &old)], "{}");
                assert_eq!(status, 200, "{body}");
                (cookie_of(&head), Instant::now())
            })
        };
        // While the call runs: someone signs in as the same user.
        std::thread::sleep(Duration::from_millis(120));
        let meanwhile = login(&addr, user);
        let signed_in = Instant::now();
        let (new, done) = rotating.join().unwrap();
        // The machine was slow to start the call, or quick to finish it: again.
        if signed_in + Duration::from_millis(50) > done || done.duration_since(began) < Duration::from_millis(250) {
            continue;
        }
        // The session the call began is the one that is left.
        assert_eq!(me(&addr, &new), 200, "the session the call itself began was ended with the others");
        assert_eq!(me(&addr, &old), 401, "the session from before the call still counts");
        assert_eq!(me(&addr, &meanwhile), 401, "a session begun while the call was ending this user's sessions still counts");
        // Nobody else's ended, and the user signs in again as ever.
        assert_eq!(me(&addr, &other), 200);
        assert_eq!(me(&addr, &login(&addr, user)), 200);
        break;
    }
    // The dashboard's button ends the sessions of a user: an id that is none (0, a negative
    // number, a word) is refused, and nothing is written for it.
    let (status, _, page) = request(&addr, "GET", "/_kumi/sessions", &[("accept", "text/html")], "");
    assert_eq!(status, 200, "{page}");
    let token = page.split("name=\"csrf\" value=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no form on:\n{page}")).to_string();
    let end =
        |id: &str| request(&addr, "POST", "/_kumi/sessions/end", &[("content-type", "application/x-www-form-urlencoded")], &format!("csrf={token}&id={id}"));
    for id in ["0", "-5", "abc", ""] {
        let (status, _, body) = end(id);
        assert!(status == 400 && body.contains("a whole number from 1"), "id {id:?}: {status} {body}");
    }
    let (_, _, page) = request(&addr, "GET", "/_kumi/sessions", &[("accept", "text/html")], "");
    assert!(!page.contains("<td>0</td>") && !page.contains("<td>-5</td>"), "{page}");
    // And without the form's token, nothing at all: not from another site's form either.
    let (status, _, _) = request(&addr, "POST", "/_kumi/sessions/end", &[("content-type", "application/x-www-form-urlencoded")], "id=99");
    assert_eq!(status, 403);
    let (status, head, _) = end("99");
    assert!(status == 303 && head.contains("done=sessions_ended"), "{status}: {head}");
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
