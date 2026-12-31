//! Which key is calling: a third column of `[api_keys] query` is `cx.actor.key_id`, and
//! `actor = "key"` is a script for keys alone. In a server, in `kumi test` and in
//! `kumi test --quick`.
use crate::capkit;
use crate::tmpkit;
use capkit::*;
use std::path::PathBuf;

const SCHEMA: &str = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\nCREATE TABLE keys (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id), role TEXT NOT NULL, name TEXT NOT NULL, key_hash TEXT NOT NULL UNIQUE);\n";

fn toml(columns: &str) -> String {
    format!("name = \"notes\"\nseed = \"seed.sql\"\n\n[api_keys]\nquery = \"SELECT {columns} FROM keys WHERE key_hash = :key_hash\"\n")
}

/// Two keys of user 1 and one of user 2: `key-one-…`, `key-two-…`, `key-three-…`.
fn seed() -> String {
    let hash = kumi_rt::sha::sha256_hex;
    format!(
        "INSERT INTO users (id, name) VALUES (1, 'Ada'), (2, 'Bo');\nINSERT INTO keys (id, user_id, role, name, key_hash) VALUES (7, 1, 'bot', 'mac-1', '{}'), (8, 1, 'bot', 'mac-2', '{}'), (9, 2, 'bot', 'mac-3', '{}');\n",
        hash("key-one-1111"),
        hash("key-two-2222"),
        hash("key-three-3333")
    )
}

const ONE: (&str, &str) = ("authorization", "Bearer key-one-1111");
const TWO: (&str, &str) = ("authorization", "Bearer key-two-2222");
const THREE: (&str, &str) = ("authorization", "Bearer key-three-3333");

/// For keys alone: who is calling, and with which key.
fn whoami(actor: &str, examples: &str) -> String {
    format!(
        "kind = \"action\"\nroute = \"POST /whoami\"\nactor = \"{actor}\"\n\n[input]\n\n[output]\nid = \"int\"\nrole = \"text\"\nkey = \"text?\"\n\n[effects]\nread = []\n{examples}"
    )
}

const WHOAMI_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { id: cx.actor.id, role: cx.actor.role.clone(), key: cx.actor.key_id.clone() })\n}\n";

const EXAMPLES: &str = r#"
[[example]]
name = "a_named_key"
input = {}
actor = { id = 1, role = "bot", key_id = "mac-1" }
ok = { id = 1, role = "bot", key = "mac-1" }

[[example]]
name = "a_number_is_text_too"
input = {}
actor = { id = 2, role = "bot", key_id = 7 }
ok = { id = 2, role = "bot", key = "7" }

[[example]]
name = "a_session_is_refused"
input = {}
actor = { id = 1, role = "bot" }
err = "forbidden"
"#;

/// A page kept per caller: each key has one of its own.
const KEPT: &str = "kind = \"page\"\nroute = \"GET /kept\"\nactor = \"user\"\ncache = { until = \"day\", per = \"actor\" }\n\n[input]\n\n[output]\nkey = \"text\"\n\n[effects]\nread = []\n\n[[example]]\nname = \"renders\"\ninput = {}\nactor = { id = 1, key_id = \"k\" }\nok = { key = \"k\" }\n";
const KEPT_BODY: &str = "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    Ok(Output { key: cx.actor.key_id.clone().unwrap_or_else(|| \"session\".to_string()) })\n}\n";

fn notes(name: &str, columns: &str, spec: &str) -> PathBuf {
    tmpkit::own(app(
        name,
        &[
            ("kumi.toml", &toml(columns)),
            ("schema.sql", SCHEMA),
            ("seed.sql", &seed()),
            ("scripts/keys/whoami/spec.toml", spec),
            ("scripts/keys/whoami/body.rs", WHOAMI_BODY),
        ],
    ))
}

#[test]
fn a_third_column_says_which_key_and_a_key_script_takes_nobody_else() {
    let dir = notes("key-text", "user_id, role, name", &whoami("key", EXAMPLES));
    for (file, text) in [("spec.toml", KEPT), ("body.rs", KEPT_BODY), ("view.html", "<p>{{ key }}</p>\n")] {
        std::fs::create_dir_all(dir.join("scripts/keys/kept")).unwrap();
        std::fs::write(dir.join("scripts/keys/kept").join(file), text).unwrap();
    }
    // Both engines give the examples the same verdict.
    for how in [&["test"][..], &["test", "--quick"][..], &["engines"][..]] {
        let (ok, out) = kumi(&dir, how);
        assert!(ok, "kumi {how:?}\n{out}");
        assert!(!out.contains("not run by") || out.contains(", 0 not run by"), "the quick engine does not know the feature:\n{out}");
    }

    let s = serve(&dir, "key-text", &[]);
    for (key, id, name) in [(ONE, 1, "mac-1"), (TWO, 1, "mac-2"), (THREE, 2, "mac-3")] {
        let a = s.request("POST", "/whoami", &[key], "{}");
        assert_eq!((a.status, a.body.as_str()), (200, format!("{{\"id\":{id},\"role\":\"bot\",\"key\":\"{name}\"}}").as_str()));
    }
    // Nobody is 401 and somebody without a key is 403, whatever their role is.
    let nobody = s.request("POST", "/whoami", &[], "{}");
    assert!(nobody.status == 401 && nobody.body.contains("unauthorized"), "{nobody:?}");
    let wrong = s.request("POST", "/whoami", &[("authorization", "Bearer not-a-key-000")], "{}");
    assert_eq!(wrong.status, 401, "{wrong:?}");
    for session in ["1:user", "1:bot", "1:key", "1:admin"] {
        let a = s.request("POST", "/whoami", &[("x-kumi-actor", session)], "{}");
        assert!(a.status == 403 && a.body.contains("forbidden"), "{session}: {a:?}");
    }
    // A browser that is signed in is not sent to sign in again: it would come straight back.
    let page = s.request("POST", "/whoami", &[("x-kumi-actor", "1:user"), ("accept", "text/html")], "{}");
    assert_eq!(page.status, 403, "{page:?}");

    // One user, two keys and a session: three pages, each of them kept.
    for _ in 0..2 {
        for (who, shown) in [(ONE, "mac-1"), (TWO, "mac-2"), (("x-kumi-actor", "1:user"), "session")] {
            let a = s.request("GET", "/kept", &[who], "");
            assert!(a.status == 200 && a.body.contains(&format!("<p>{shown}</p>")), "{shown}: {a:?}");
        }
    }
}

#[test]
fn a_number_is_an_id_too_and_two_columns_are_as_before() {
    let any = "\n[[example]]\nname = \"by_session\"\ninput = {}\nok = { id = 1, role = \"user\", key = nil }\n".replace("nil", "\"\"");
    let any = any.replace(", key = \"\"", "");
    let dir = notes("key-int", "user_id, role, id", &whoami("user", &any));
    let s = serve(&dir, "key-int", &[]);
    assert_eq!(s.request("POST", "/whoami", &[TWO], "{}").body, "{\"id\":1,\"role\":\"bot\",\"key\":\"8\"}");
    assert_eq!(s.request("POST", "/whoami", &[ADA], "{}").body, "{\"id\":1,\"role\":\"user\",\"key\":null}");
    drop(s);

    // Two columns: who and which role, and no key id. A script for keys still takes the key.
    std::fs::write(dir.join("kumi.toml"), toml("user_id, role")).unwrap();
    std::fs::write(dir.join("scripts/keys/whoami/spec.toml"), whoami("key", EXAMPLES)).unwrap();
    let s = serve(&dir, "key-two-columns", &[]);
    assert_eq!(s.request("POST", "/whoami", &[ONE], "{}").body, "{\"id\":1,\"role\":\"bot\",\"key\":null}");
    assert_eq!(s.request("POST", "/whoami", &[ADA], "{}").status, 403);
}

#[test]
fn what_a_key_script_may_not_say_has_a_fix() {
    // An app without keys has nobody to call it.
    let dir = notes("key-none", "user_id, role, name", &whoami("key", ""));
    std::fs::write(dir.join("kumi.toml"), "name = \"notes\"\n").unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E003]") && out.contains("[api_keys]"), "{out}");

    std::fs::write(
        dir.join("scripts/keys/whoami/spec.toml"),
        whoami("user", "\n[[example]]\nname = \"x\"\ninput = {}\nactor = { id = 1, key_id = \"a\" }\nok = { id = 1 }\n"),
    )
    .unwrap();
    let (ok, out) = kumi(&dir, &["check"]);
    assert!(!ok && out.contains("error[E013]") && out.contains("key_id") && out.contains("[api_keys]"), "{out}");

    std::fs::write(dir.join("kumi.toml"), toml("user_id, role, name")).unwrap();
    let (_, said) = kumi(&dir, &["show", "keys/whoami"]);
    assert!(said.contains("key_id: Option<String>"), "{said}");
}
