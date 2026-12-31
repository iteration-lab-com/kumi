//! Fuzz target: the check of an incoming webhook's signature (`webhook.rs`).
//!
//! The signature header, the timestamp header and the body all come from whoever can reach
//! the server, and the check decides whether a script runs for them.
//!
//! What must hold:
//!
//! 1. **Nothing panics** on any header value and any body, in either scheme.
//! 2. **Only the holder of the secret gets through.** A request passes exactly when its
//!    signature header carries HMAC-SHA-256 of these bytes (and, where a time is signed, of
//!    this time) under this secret, and the time is within the tolerance. Whatever is done to
//!    a signed request (a byte of the body, of the signature, of the time changed; headers
//!    dropped, doubled, cut, padded with noise) either leaves it the same request or makes
//!    it one that is refused.
//! 3. **The readers agree with what they read.** A `Stripe-Signature` that is read gives a
//!    time of at most twelve digits and signatures of 32 bytes each; hex and base64 that are
//!    read, written again, read the same.
//!
//! The named tests at the end are inputs worth keeping by name.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick};
use kumi_rt::run::Rng;
use kumi_rt::sha;
use kumi_rt::webhook::{self, Encoding, Refused, Scheme, Webhook};

const NOW: i64 = 1_800_000_000_000;

fn hooks() -> [Webhook; 4] {
    let base =
        Webhook { script: "s", secret: "S", scheme: Scheme::Hmac, header: "x-signature", encoding: Encoding::Hex, prefix: "", timestamp: None, tolerance: 0 };
    [
        Webhook { scheme: Scheme::Stripe, header: webhook::STRIPE_HEADER, tolerance: 300, ..base },
        Webhook { prefix: "sha256=", ..base },
        Webhook { encoding: Encoding::Base64, timestamp: Some("x-timestamp"), tolerance: 60, ..base },
        Webhook { encoding: Encoding::Base64, prefix: "v1=", ..base },
    ]
}

fn text(rng: &mut Rng, max: usize) -> String {
    String::from_utf8_lossy(&noise(rng, max)).into_owned()
}

/// A header value shaped like a signature header, with the mistakes senders and forgers make.
fn header_like(rng: &mut Rng) -> String {
    let part = |rng: &mut Rng| match below(rng, 9) {
        0 => format!("t={}", rng.next() % 4_000_000_000),
        1 => format!("v1={}", sha::hex(&rng.next().to_le_bytes().repeat(4))),
        2 => format!("v1={}", "a".repeat(below(rng, 140))),
        3 => format!("{}={}", pick(rng, &["t", "v1", "v0", "", "T", "sha256", " t "]), text(rng, 20)),
        4 => "t=".to_string() + &"9".repeat(below(rng, 30)),
        5 => text(rng, 40),
        6 => String::new(),
        7 => format!("sha256={}", sha::hex(&rng.next().to_le_bytes().repeat(4))),
        _ => "=".repeat(below(rng, 5)),
    };
    let n = 1 + below(rng, 12);
    (0..n).map(|_| part(rng)).collect::<Vec<_>>().join(pick(rng, &[",", ", ", ";", ",,", " "]))
}

#[test]
fn fuzz_no_header_and_no_body_makes_the_check_panic_or_pass() {
    fuzzkit::run("fuzz_no_header_and_no_body_makes_the_check_panic_or_pass", 60_000, |rng| {
        let hooks = hooks();
        let w = &hooks[below(rng, hooks.len())];
        let body = noise(rng, 200);
        let value = if one_in(rng, 3) { text(rng, 300) } else { header_like(rng) };
        fuzzkit::input(value.as_bytes());
        let mut headers = vec![(if one_in(rng, 8) { "X-Other".to_string() } else { w.header.to_string() }, value.clone())];
        if let Some(name) = w.timestamp {
            headers.push((name.to_string(), if one_in(rng, 2) { (NOW / 1000).to_string() } else { text(rng, 16) }));
        }
        // The secret is 16 random bytes nobody in this test signs with: nothing can pass.
        let secret = sha::hex(&rng.next().to_le_bytes()) + "-unseen";
        let got = webhook::check(w, &secret, &headers, &body, NOW);
        assert!(got.is_err(), "a request passed without the secret: {got:?} for {value:?}");
        // What the Stripe reader accepts is a time and signatures of the right size.
        if let Some((t, signatures)) = webhook::stripe_header(&value) {
            assert!((0..1_000_000_000_000).contains(&t), "{t}");
            assert!(!signatures.is_empty() && signatures.len() <= 8 && signatures.iter().all(|s| s.len() == 32), "{signatures:?}");
        }
        // The decoders give back what they were given, in the spelling they write.
        if let Some(bytes) = webhook::hex_decode(&value) {
            assert_eq!(sha::hex(&bytes), value.to_ascii_lowercase());
        }
        if let Some(bytes) = webhook::base64_decode(&value) {
            assert!(bytes.len() <= 66 && !bytes.is_empty(), "{}", bytes.len());
        }
    });
}

#[test]
fn fuzz_a_signed_request_passes_and_any_change_to_it_is_refused() {
    fuzzkit::run("fuzz_a_signed_request_passes_and_any_change_to_it_is_refused", 40_000, |rng| {
        let hooks = hooks();
        let w = &hooks[below(rng, hooks.len())];
        let body = noise(rng, 300);
        let secret = text(rng, 40) + "k";
        if secret.contains(['\r', '\n', '\0']) {
            return; // not a value the server takes for a secret
        }
        let age = (below(rng, 40) as i64 - 20) * 1000;
        let headers = webhook::sign(w, &secret, &body, NOW - age);
        fuzzkit::input(format!("{headers:?} / {}", fuzzkit::show(&body)).as_bytes());
        assert_eq!(webhook::check(w, &secret, &headers, &body, NOW), Ok(()), "a signed request was refused");

        // One change, somewhere.
        let (mut body2, mut headers2) = (body.clone(), headers.clone());
        match below(rng, 6) {
            0 => {
                mutate(rng, &mut body2);
            }
            1 => {
                let at = below(rng, headers2.len());
                let mut bytes = headers2[at].1.clone().into_bytes();
                mutate(rng, &mut bytes);
                headers2[at].1 = String::from_utf8_lossy(&bytes).into_owned();
            }
            2 => {
                headers2.remove(below(rng, headers2.len()));
            }
            3 => {
                // The signature of another body, or under another secret.
                let other = webhook::sign(w, if one_in(rng, 2) { "another secret" } else { &secret }, b"another body", NOW - age);
                headers2[0].1 = other[0].1.clone();
            }
            4 => {
                // Later: the same request, replayed after the tolerance.
                let late = NOW + (w.tolerance + 21 + below(rng, 1000) as i64) * 1000;
                let got = webhook::check(w, &secret, &headers, &body, late);
                match w.tolerance {
                    0 => assert_eq!(got, Ok(()), "no time is signed, so the request does not age"),
                    _ => assert_eq!(got, Err(Refused::Stale)),
                }
                return;
            }
            _ => {
                // A second signature in front of the right one: one that matches is enough.
                headers2[0].1 = match w.scheme {
                    Scheme::Stripe => headers2[0].1.replacen(",v1=", &format!(",v1={},v1=", "0".repeat(64)), 1),
                    Scheme::Svix => {
                        let sig = headers2.iter_mut().find(|(k, _)| k == w.header).unwrap();
                        sig.1 = format!("v1,{} {}", "A".repeat(43) + "=", sig.1);
                        headers2[0].1.clone()
                    }
                    Scheme::Hmac => {
                        format!("{}{}, {}", w.prefix, if w.encoding == Encoding::Hex { "0".repeat(64) } else { "A".repeat(43) + "=" }, headers2[0].1)
                    }
                    Scheme::Token | Scheme::None => headers2[0].1.clone(),
                };
                assert_eq!(webhook::check(w, &secret, &headers2, &body, NOW), Ok(()), "{headers2:?}");
                return;
            }
        }
        let same = body2 == body && headers2 == headers;
        let got = webhook::check(w, &secret, &headers2, &body2, NOW);
        // A change to the body or to the time is always refused. A change to the signature's
        // spelling may leave it the same signature (the case of a hex digit, base64 padding).
        if same {
            assert_eq!(got, Ok(()));
        } else if body2 != body {
            assert!(got.is_err(), "another body passed: {got:?}");
        } else if got.is_ok() {
            let spelled = |v: &str| v.to_ascii_lowercase().replace(['=', ' '], "");
            let unchanged = headers.iter().zip(&headers2).all(|(a, b)| {
                a.0 == b.0
                    && (a.1 == b.1
                        || (a.0 == w.header && spelled(&a.1) == spelled(&b.1))
                        || webhook::seconds(&a.1) == webhook::seconds(&b.1) && webhook::seconds(&a.1).is_some())
            });
            let same_bytes = signature_bytes(w, &headers) == signature_bytes(w, &headers2) && time_of(w, &headers) == time_of(w, &headers2);
            assert!(headers.len() == headers2.len() && (unchanged || same_bytes), "a changed request passed: {headers:?} became {headers2:?}");
        }
    });
}

/// The signatures a header holds, decoded, however they are spelled.
fn signature_bytes(w: &Webhook, headers: &[(String, String)]) -> Vec<Vec<u8>> {
    let Some((_, value)) = headers.iter().find(|(k, _)| k == w.header) else { return Vec::new() };
    match w.scheme {
        Scheme::Stripe => webhook::stripe_header(value).map(|(_, s)| s).unwrap_or_default(),
        Scheme::Svix => webhook::svix_header(value).unwrap_or_default(),
        Scheme::Hmac => value
            .split(',')
            .filter_map(|p| p.trim().strip_prefix(w.prefix))
            .filter_map(|t| if w.encoding == Encoding::Hex { webhook::hex_decode(t) } else { webhook::base64_decode(t) })
            .collect(),
        Scheme::Token | Scheme::None => Vec::new(),
    }
}

/// The time a request says it was signed at.
fn time_of(w: &Webhook, headers: &[(String, String)]) -> Option<i64> {
    match (w.scheme, w.timestamp) {
        (Scheme::Stripe, _) => headers.iter().find(|(k, _)| k == w.header).and_then(|(_, v)| webhook::stripe_header(v)).map(|(t, _)| t),
        (_, Some(name)) => headers.iter().find(|(k, _)| k == name).and_then(|(_, v)| webhook::seconds(v)),
        _ => None,
    }
}

#[test]
fn a_signature_cut_short_or_padded_is_not_a_signature() {
    let w = hooks()[0];
    let body = b"{}";
    let right = webhook::sign(&w, "k", body, NOW);
    let value = &right[0].1;
    assert_eq!(webhook::check(&w, "k", &right, body, NOW), Ok(()));
    for cut in 1..value.len() {
        let headers = vec![(w.header.to_string(), value[..cut].to_string())];
        assert!(webhook::check(&w, "k", &headers, body, NOW).is_err(), "passed with {:?}", &value[..cut]);
    }
    // A longer signature is another signature.
    for padded in [format!("{value}0"), format!("{value}00"), value.replace("v1=", "v1=00")] {
        let headers = vec![(w.header.to_string(), padded.clone())];
        assert!(webhook::check(&w, "k", &headers, body, NOW).is_err(), "passed with {padded:?}");
    }
    // Spellings that leave it the same time and the same signature are the same request:
    // a space around a part, a zero in front of the seconds.
    for same in [format!(" {value}"), value.replace("v1=", "v1= "), value.replace("t=", "t=0")] {
        let headers = vec![(w.header.to_string(), same.clone())];
        assert_eq!(webhook::check(&w, "k", &headers, body, NOW), Ok(()), "{same:?}");
    }
}

#[test]
fn the_header_is_found_whatever_its_case_and_the_first_one_counts() {
    let w = hooks()[1];
    let right = webhook::sign(&w, "k", b"x", NOW);
    let shouted = vec![("X-SIGNATURE".to_string(), right[0].1.clone())];
    assert_eq!(webhook::check(&w, "k", &shouted, b"x", NOW), Ok(()));
    // A forged header in front of the right one is the one that is read.
    let two = vec![("x-signature".to_string(), format!("sha256={}", "0".repeat(64))), right[0].clone()];
    assert_eq!(webhook::check(&w, "k", &two, b"x", NOW), Err(Refused::Mismatch));
}
