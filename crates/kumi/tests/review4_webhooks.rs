//! A signed webhook's input comes from what was signed (fourth review, 2026-12-05). The
//! signature covers the body. The query string is nobody's: with a field read from the
//! query string before the body, whoever could send a signed request again (within the
//! minutes its time allows) could give it another id, and the script that tells events
//! apart by their id took the same event twice.
//!
//!   cargo test -p kumi --test review4_webhooks -- --nocapture
use crate::capkit;
use capkit::*;
use kumi_rt::webhook::{Encoding, Scheme, Webhook, sign};

const SPEC: &str = r#"kind = "action"
route = "POST /hooks/pay"
actor = "public"
doc = "Credit an account once for each payment the provider reports."

[webhook]
secret = "PAY_SECRET"
scheme = "stripe"

[input]
id = { type = "text", min = 1, max = 100 }

[output]
credited = "bool"

[effects]
write = ["payments"]

[query.seen]
sql = "SELECT id FROM payments WHERE event_id = :event"
args = { event = "text" }
returns = "one?"

[query.credit]
sql = "INSERT INTO payments (event_id, amount) VALUES (:event, :amount)"
args = { event = "text", amount = "int" }
returns = "id"

[[example]]
name = "credits a payment once"
payload = '{"id": "evt_1", "amount": 500}'
ok = { credited = true }
"#;

const BODY: &str = r#"pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.seen(&input.id)?.is_some() {
        return Ok(Output { credited: false });
    }
    cx.db.credit(&input.id, cx.payload.int("amount").unwrap_or(0))?;
    Ok(Output { credited: true })
}
"#;

const HOOK: Webhook = Webhook {
    script: "hooks/pay",
    secret: "PAY_SECRET",
    scheme: Scheme::Stripe,
    header: "stripe-signature",
    encoding: Encoding::Hex,
    prefix: "",
    timestamp: None,
    tolerance: 300,
};

#[test]
fn a_signed_event_sent_again_with_another_id_in_the_address_is_not_another_event() {
    let dir = app(
        "r4-hooks",
        &[
            ("schema.sql", "CREATE TABLE payments (id INTEGER PRIMARY KEY, event_id TEXT NOT NULL UNIQUE, amount INTEGER NOT NULL);\n"),
            ("scripts/hooks/pay/spec.toml", SPEC),
            ("scripts/hooks/pay/body.rs", BODY),
        ],
    );
    let secret = "whsec_review4";
    let server = serve(&dir, "r4-hooks", &[("PAY_SECRET", secret)]);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let body = r#"{"id": "evt_77", "amount": 500}"#;
    let signed = sign(&HOOK, secret, body.as_bytes(), now);
    let headers: Vec<(&str, &str)> = std::iter::once(JSON).chain(signed.iter().map(|(k, v)| (k.as_str(), v.as_str()))).collect();
    let credited = || (server.sql_int("SELECT COUNT(*) FROM payments"), server.sql_int("SELECT COALESCE(SUM(amount), 0) FROM payments"));

    // The provider's request: credited.
    let a = server.request("POST", "/hooks/pay", &headers, body);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"credited\":true}"), "{a:?}");
    // Sent again as it was: the script knows the event.
    let a = server.request("POST", "/hooks/pay", &headers, body);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"credited\":false}"), "{a:?}");
    assert_eq!(credited(), (1, 500));
    // Sent again with another id in the address, and the body and its signature untouched.
    for query in ["?id=evt_78", "?id=evt_79&x=1", "?id=evt_77"] {
        let a = server.request("POST", &format!("/hooks/pay{query}"), &headers, body);
        assert!(a.status == 400 || a.status == 422, "{query}: {a:?}");
        assert_eq!(credited(), (1, 500), "{query}: the same payment was credited again");
    }
    // A field of the address that the body does not have is still read, and is not signed:
    // nothing here promises more than that the body is the sender's.
    let a = server.request("POST", "/hooks/pay?note=x", &headers, body);
    assert_eq!((a.status, a.body.as_str()), (200, "{\"credited\":false}"), "{a:?}");
    drop(server);
    let _ = std::fs::remove_dir_all(&dir);
}
