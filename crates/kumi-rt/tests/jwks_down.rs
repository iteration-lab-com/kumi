//! A provider of tokens that does not answer: what every token that arrives meanwhile costs.
use kumi_rt::jwt::{self, JwtDecl};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Whoever sends something that looks like a token made the server ask the provider, once per
/// request and each time for as long as a fetch may take.
#[test]
fn tokens_do_not_each_ask_a_provider_that_is_down() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/jwks.json", listener.local_addr().unwrap().port());
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        // Accepted and closed: no answer.
        for sock in listener.incoming() {
            count.fetch_add(1, Ordering::SeqCst);
            drop(sock);
        }
    });
    jwt::declare(JwtDecl {
        jwks_url: Some(Box::leak(url.into_boxed_str())),
        jwks_url_env: None,
        issuer: Some("https://issuer.example"),
        issuer_env: None,
        audience: None,
        audience_env: None,
        role: "user",
        role_claim: None,
        query: None,
        resource_metadata: None,
        optional: false,
    });
    jwt::init_from_env().unwrap();
    // {"alg":"RS256","kid":"k"} . {"iss":"https://issuer.example","sub":"u"} . made up
    let token = "eyJhbGciOiJSUzI1NiIsImtpZCI6ImsifQ.eyJpc3MiOiJodHRwczovL2lzc3Vlci5leGFtcGxlIiwic3ViIjoidSJ9.AAAA";
    assert!(jwt::authenticate_claims_only(token, 0).is_none());
    let once = asked.load(Ordering::SeqCst);
    assert!(once > 0, "the provider was not asked at all");
    for _ in 0..20 {
        assert!(jwt::authenticate_claims_only(token, 0).is_none());
    }
    assert_eq!(asked.load(Ordering::SeqCst), once);
}
