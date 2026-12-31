//! The idempotency key of an outgoing request, in a process that serves (a test binary of
//! its own, because it says so for the whole process).
//!
//! A call that is run again from the start (its pooled connection was dead before the
//! database acknowledged anything) makes its requests again. The receiver tells the second
//! from a new request by the key, so the key must be the same both times: it comes from the
//! call's seed. It is not a secret. When `cx.rng.token()` became the operating system's in
//! a server, the key, which was made with it, became a new one on every run.
//!
//!   cargo test -p kumi-rt --test outbound_key
use kumi_rt::outbound::{Host, Http, Memo};
use kumi_rt::sqlite::Sqlite;
use kumi_rt::tx::Tx;

static HOSTS: &[Host] = &[Host {
    host: "hooks.example.org",
    secret: None,
    header: None,
    answer: (200, "{}"),
    headers: &[],
    bearer: false,
    field: None,
    timeout_secs: None,
    max_bytes: None,
    user_agent: None,
    follow_redirects: false,
    basic: false,
    raw_authorization: false,
    upgrade_http: false,
    allow_http: false,
    allow_private: false,
    json_secrets: &[],
}];

/// The keys of the two requests a call with this seed makes.
fn keys(seed: u64) -> Vec<String> {
    let mut c = Sqlite::memory();
    let tx = Tx::share(&mut c, true, false);
    let mut http = Http::new("shop/pay", HOSTS, tx.clone(), seed, false, true, Memo::default());
    http.post_json_later("https://hooks.example.org/a", "{}");
    http.post_json_later("https://hooks.example.org/b", "{}");
    let (sent, refused, _) = http.finish();
    assert!(refused.is_none());
    sent.into_iter().map(|out| out.key).collect()
}

#[test]
fn a_call_run_again_gives_its_requests_the_same_keys() {
    // From here on this process is a server: a token a script asks for is the system's.
    kumi_rt::run::tokens_from_the_system();
    let mut rng = kumi_rt::run::Rng::new(7);
    assert_ne!(rng.token(), kumi_rt::run::Rng::new(7).token(), "a server's tokens are not the seed's");
    // The keys are the call's: the same for the same seed, one per request, others for another call.
    let first = keys(7);
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())) && first[0] != first[1], "{first:?}");
    assert_eq!(keys(7), first, "the same call, run again, sent its requests under other keys");
    assert_ne!(keys(8), first);
}
