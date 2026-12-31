//! A token a script makes for a real caller (`cx.rng.token()`: an API key, an invitation, a
//! link that resets a password) must be a secret. It used to be two numbers of the call's
//! generator, whose whole state is 64 bits: with the first half of a token anyone could
//! work out the second. This test does that to tokens a built app hands out over HTTP.
//!
//!   cargo test -p kumi --test review3_tokens -- --nocapture
use crate::pgkit;
use pgkit::*;

const SPEC: &str = r#"kind = "action"
route = "POST /token"
actor = "public"
doc = "A token."

[input]

[output]
token = "text"
number = "int"

[[example]]
name = "a test's token is the same on every run"
input = {}
ok = {}
"#;

/// The number the call's generator gives after `seen`: the steps of `Rng::next`, backwards,
/// lead from one of its numbers to the state it came from.
fn after(seen: u64) -> u64 {
    let mut z = seen;
    z = z ^ (z >> 31) ^ (z >> 62);
    z = z.wrapping_mul(0x319642B2D24D8EC3);
    z = z ^ (z >> 27) ^ (z >> 54);
    z = z.wrapping_mul(0x96DE1B173F119089);
    z = z ^ (z >> 30) ^ (z >> 60);
    kumi_rt::run::Rng::with_tokens(z, false).next()
}

#[test]
fn a_token_from_a_server_cannot_be_worked_out_from_part_of_it() {
    // The attack works on the generator's own numbers, which is what a token used to be.
    let mut rng = kumi_rt::run::Rng::with_tokens(42, false);
    let (first, second) = (rng.next(), rng.next());
    assert_eq!(after(first), second);

    let dir = tmp("r3-tokens");
    write(&dir, "kumi.toml", "name = \"tokens\"\n");
    write(&dir, "schema.sql", "CREATE TABLE notes (id INTEGER PRIMARY KEY);\n");
    script(
        &dir,
        "keys/token",
        SPEC,
        "pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {\n    let _ = input;\n    let number = cx.rng.range(0, i64::MAX);\n    Ok(Output { token: cx.rng.token(), number })\n}\n",
    );
    let (ok, out) = kumi(&dir, &["test"]);
    assert!(ok, "{out}");
    let binary = build_plain(&dir);
    let db = tmp("r3-tokens.db");
    let s = Server::start(&binary, db.to_str().unwrap(), "r3-tokens", &[]).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        let (status, _, body) = request(&s.addr, "POST", "/token", &[("content-type", "application/json"), ("accept", "application/json")], "{}");
        assert_eq!(status, 200, "{body}");
        let token = body.split("\"token\":\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("no token in {body}")).to_string();
        assert!(token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()), "{token}");
        let (first, second) = (u64::from_str_radix(&token[..16], 16).unwrap(), u64::from_str_radix(&token[16..], 16).unwrap());
        assert!(after(first) != second, "the second half of {token} follows from its first half");
        assert!(seen.insert(token));
    }
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
