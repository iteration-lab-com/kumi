//! The `tiktok` webhook scheme: one header, `TikTok-Signature: t=<unix seconds>,s=<hex>`,
//! where `s` is HMAC-SHA-256 of `<t>.<raw body>` under the app's client secret. The spec's
//! `scheme = "tiktok"` runs as the runtime's `Stripe` scheme with the prefix `s=`, so what
//! holds for `Stripe-Signature` must hold here with `s` in place of `v1`, and a `v1` entry
//! must count for nothing.
//!
//! The fuzz cases at the end hold the reader of the header to the same promises as
//! `fuzz_webhook.rs` holds the Stripe one: nothing panics, nothing passes without the secret,
//! and any change to a signed request is refused.
mod fuzzkit;

use fuzzkit::{below, mutate, noise, one_in, pick};
use kumi_rt::run::Rng;
use kumi_rt::sha;
use kumi_rt::webhook::{self, Encoding, Refused, Scheme, Webhook};

/// What `scheme = "tiktok"` with `secret = "TIKTOK_CLIENT_SECRET"` generates.
const TIKTOK: Webhook = Webhook {
    script: "tiktok/webhook",
    secret: "TIKTOK_CLIENT_SECRET",
    scheme: Scheme::Stripe,
    header: webhook::TIKTOK_HEADER,
    encoding: Encoding::Hex,
    prefix: webhook::TIKTOK_PREFIX,
    timestamp: None,
    tolerance: webhook::DEFAULT_TOLERANCE,
};

const NOW: i64 = 1_800_000_000_000;
const SECRET: &str = "tiktok_client_secret_value";

fn h(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The signature a sender writes for `body` at `t`, as TikTok's documentation describes it.
fn mac(secret: &str, t: i64, body: &[u8]) -> String {
    sha::hex(&sha::hmac(secret.as_bytes(), &[format!("{t}.").as_bytes(), body].concat()))
}

#[test]
fn a_request_signed_as_tiktok_describes_is_accepted() {
    let body = br#"{"client_key":"ck_1","event":"video.publish.complete","create_time":1800000000,"user_openid":"u_1","content":"{\"publish_id\":\"p_1\"}"}"#;
    let t = NOW / 1000;
    let value = format!("t={t},s={}", mac(SECRET, t, body));
    // The header is found whatever its case, as TikTok spells it or as a proxy lowers it.
    for name in ["TikTok-Signature", "tiktok-signature", "TIKTOK-SIGNATURE"] {
        assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[(name, &value)]), body, NOW), Ok(()), "{name}");
    }
    // What `sign` writes (the generated tests' signer) is the same form.
    let signed = webhook::sign(&TIKTOK, SECRET, body, NOW);
    assert_eq!(signed, h(&[("tiktok-signature", &value)]));
    assert_eq!(webhook::check(&TIKTOK, SECRET, &signed, body, NOW), Ok(()));
    assert_eq!(webhook::check(&TIKTOK, webhook::TEST_SECRET, &webhook::test_headers(&TIKTOK, body, NOW, true), body, NOW), Ok(()));
    assert_eq!(webhook::check(&TIKTOK, webhook::TEST_SECRET, &webhook::test_headers(&TIKTOK, body, NOW, false), body, NOW), Err(Refused::Mismatch));
    // Upper-case hex and spaces around an entry are the same signature.
    let spelled = format!("t={t}, s={}", mac(SECRET, t, body).to_ascii_uppercase());
    assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &spelled)]), body, NOW), Ok(()));
    // The reader gives the time and the signature as the documentation's example has them.
    let example = "t=1633174587,s=18494715036ac4416a1d0a673871a2edbcfc94d94bd88ccd2c5ec9b3425afe66";
    let (time, signatures) = webhook::tiktok_header(example).expect("the documented form is read");
    assert_eq!((time, signatures.len(), sha::hex(&signatures[0])), (1_633_174_587, 1, example[15..].to_string()));
    // An empty body is a body.
    assert_eq!(webhook::check(&TIKTOK, SECRET, &webhook::sign(&TIKTOK, SECRET, b"", NOW), b"", NOW), Ok(()));
}

#[test]
fn several_signatures_pass_when_one_matches_and_only_s_entries_count() {
    let body = b"{\"event\":\"authorization.removed\"}";
    let t = NOW / 1000;
    let right = mac(SECRET, t, body);
    let wrong = "00".repeat(32);
    for value in
        [format!("t={t},s={wrong},s={right}"), format!("t={t},s={right},s={wrong}"), format!("s={right},t={t}"), format!("t={t},v0=ffff,s={right},x=anything")]
    {
        assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &value)]), body, NOW), Ok(()), "{value}");
    }
    // Stripe's `v1` is not TikTok's `s`: the right signature under another name is no signature.
    assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &format!("t={t},v1={right}"))]), body, NOW), Err(Refused::Unreadable));
    // Only wrong ones: refused, however many.
    let many = format!("t={t},{}", vec![format!("s={wrong}"); 8].join(","));
    assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &many)]), body, NOW), Err(Refused::Mismatch));
    // At most eight are tried: a right one after eight wrong ones is not looked at.
    let late = format!("{many},s={right}");
    assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &late)]), body, NOW), Err(Refused::Mismatch));
}

#[test]
fn a_missing_garbled_or_wrong_header_is_refused_as_such() {
    let body = b"{}";
    // No header, or only the Stripe one.
    assert_eq!(webhook::check(&TIKTOK, SECRET, &[], body, NOW), Err(Refused::NoSignature));
    let stripe = webhook::sign(&Webhook { header: webhook::STRIPE_HEADER, prefix: "", ..TIKTOK }, SECRET, body, NOW);
    assert_eq!(webhook::check(&TIKTOK, SECRET, &stripe, body, NOW), Err(Refused::NoSignature));
    let sig = "ab".repeat(32);
    let garbled = [
        String::new(),
        "t=1".into(),
        format!("s={sig}"),
        "t=,s=".into(),
        "t=1,s=zz".into(),
        "t=1,s=abc".into(),
        format!("t=1,s={}", "ab".repeat(31)),
        format!("t=1,s={}", "ab".repeat(33)),
        format!("t=-1,s={sig}"),
        format!("t=1.5,s={sig}"),
        format!("t=1,t=2,s={sig}"),
        format!("t=1;s={sig}"),
        format!("t=1,s={sig},garbage"),
        format!("t=9999999999999,s={sig}"),
        "garbage".into(),
    ];
    for value in garbled {
        assert_eq!(webhook::tiktok_header(&value), None, "{value:?}");
        assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &value)]), body, NOW), Err(Refused::Unreadable), "{value:?}");
    }
    // A forged header in front of the right one is the one that is read.
    let right = webhook::sign(&TIKTOK, SECRET, body, NOW);
    let two = vec![("tiktok-signature".to_string(), format!("t={},s={}", NOW / 1000, "0".repeat(64))), right[0].clone()];
    assert_eq!(webhook::check(&TIKTOK, SECRET, &two, body, NOW), Err(Refused::Mismatch));
    // Another body, another secret.
    assert_eq!(webhook::check(&TIKTOK, SECRET, &right, b"{ }", NOW), Err(Refused::Mismatch));
    assert_eq!(webhook::check(&TIKTOK, "another secret", &right, body, NOW), Err(Refused::Mismatch));
}

#[test]
fn a_signed_time_outside_the_tolerance_is_refused_either_way() {
    let limit = TIKTOK.tolerance;
    for (age, want) in [(0, Ok(())), (limit, Ok(())), (limit + 1, Err(Refused::Stale)), (-limit, Ok(())), (-limit - 1, Err(Refused::Stale))] {
        let headers = webhook::sign(&TIKTOK, SECRET, b"x", NOW - age * 1000);
        assert_eq!(webhook::check(&TIKTOK, SECRET, &headers, b"x", NOW), want, "{age} s old");
    }
    // A shorter tolerance from the spec is the one used.
    let tight = Webhook { tolerance: 5, ..TIKTOK };
    assert_eq!(webhook::check(&tight, SECRET, &webhook::sign(&tight, SECRET, b"x", NOW - 6000), b"x", NOW), Err(Refused::Stale));
    // The time is part of what is signed: moving an old one to now breaks the signature.
    let old_t = NOW / 1000 - 3600;
    let moved = format!("t={},s={}", NOW / 1000, mac(SECRET, old_t, b"x"));
    assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &moved)]), b"x", NOW), Err(Refused::Mismatch));
    // A stale request is refused as stale even with a right signature: a replay.
    let replay = format!("t={old_t},s={}", mac(SECRET, old_t, b"x"));
    assert_eq!(webhook::check(&TIKTOK, SECRET, &h(&[("tiktok-signature", &replay)]), b"x", NOW), Err(Refused::Stale));
}

#[test]
fn a_header_named_by_the_spec_is_read_in_its_place() {
    // `header = "x-tiktok-signature"` when a proxy renames it.
    let renamed = Webhook { header: "x-tiktok-signature", ..TIKTOK };
    let headers = webhook::sign(&renamed, SECRET, b"x", NOW);
    assert_eq!(headers[0].0, "x-tiktok-signature");
    assert_eq!(webhook::check(&renamed, SECRET, &headers, b"x", NOW), Ok(()));
    assert_eq!(webhook::check(&TIKTOK, SECRET, &headers, b"x", NOW), Err(Refused::NoSignature));
}

fn text(rng: &mut Rng, max: usize) -> String {
    String::from_utf8_lossy(&noise(rng, max)).into_owned()
}

/// A header value shaped like `TikTok-Signature`, with the mistakes senders and forgers make.
fn header_like(rng: &mut Rng) -> String {
    let part = |rng: &mut Rng| match below(rng, 9) {
        0 => format!("t={}", rng.next() % 4_000_000_000),
        1 => format!("s={}", sha::hex(&rng.next().to_le_bytes().repeat(4))),
        2 => format!("s={}", "a".repeat(below(rng, 140))),
        3 => format!("{}={}", pick(rng, &["t", "s", "v1", "", "S", " s ", "st"]), text(rng, 20)),
        4 => "t=".to_string() + &"9".repeat(below(rng, 30)),
        5 => text(rng, 40),
        6 => String::new(),
        7 => format!("v1={}", sha::hex(&rng.next().to_le_bytes().repeat(4))),
        _ => "=".repeat(below(rng, 5)),
    };
    let n = 1 + below(rng, 12);
    (0..n).map(|_| part(rng)).collect::<Vec<_>>().join(pick(rng, &[",", ", ", ";", ",,", " "]))
}

#[test]
fn fuzz_no_tiktok_header_passes_without_the_secret() {
    fuzzkit::run("fuzz_no_tiktok_header_passes_without_the_secret", 40_000, |rng| {
        let body = noise(rng, 200);
        let value = if one_in(rng, 3) { text(rng, 300) } else { header_like(rng) };
        fuzzkit::input(value.as_bytes());
        let name = if one_in(rng, 8) { "x-other" } else { TIKTOK.header };
        let secret = sha::hex(&rng.next().to_le_bytes()) + "-unseen";
        let got = webhook::check(&TIKTOK, &secret, &h(&[(name, &value)]), &body, NOW);
        assert!(got.is_err(), "a request passed without the secret: {got:?} for {value:?}");
        // What the reader accepts is a time of at most twelve digits and one to eight
        // signatures of 32 bytes, each spelled in the header as `s=<hex>`.
        if let Some((t, signatures)) = webhook::tiktok_header(&value) {
            assert!((0..1_000_000_000_000).contains(&t), "{t}");
            assert!(!signatures.is_empty() && signatures.len() <= 8 && signatures.iter().all(|s| s.len() == 32), "{signatures:?}");
            for s in &signatures {
                let hex = sha::hex(s);
                assert!(value.to_ascii_lowercase().contains(&hex), "{hex} is not in {value:?}");
            }
        }
    });
}

#[test]
fn fuzz_a_signed_tiktok_request_passes_and_any_change_to_it_is_refused() {
    fuzzkit::run("fuzz_a_signed_tiktok_request_passes_and_any_change_to_it_is_refused", 30_000, |rng| {
        let body = noise(rng, 300);
        let secret = text(rng, 40) + "k";
        let age = (below(rng, 40) as i64 - 20) * 1000;
        let headers = webhook::sign(&TIKTOK, &secret, &body, NOW - age);
        fuzzkit::input(format!("{headers:?} / {}", fuzzkit::show(&body)).as_bytes());
        assert_eq!(webhook::check(&TIKTOK, &secret, &headers, &body, NOW), Ok(()), "a signed request was refused");
        let (mut body2, mut value) = (body.clone(), headers[0].1.clone());
        match below(rng, 4) {
            0 => mutate(rng, &mut body2),
            1 => {
                let mut bytes = value.into_bytes();
                mutate(rng, &mut bytes);
                value = String::from_utf8_lossy(&bytes).into_owned();
            }
            2 => value = webhook::sign(&TIKTOK, &secret, b"another body", NOW - age)[0].1.clone(),
            _ => {
                let late = NOW + (TIKTOK.tolerance + 21 + below(rng, 1000) as i64) * 1000;
                assert_eq!(webhook::check(&TIKTOK, &secret, &headers, &body, late), Err(Refused::Stale));
                return;
            }
        }
        let got = webhook::check(&TIKTOK, &secret, &h(&[(TIKTOK.header, &value)]), &body2, NOW);
        if body2 != body {
            assert!(got.is_err(), "another body passed: {got:?}");
        } else if got.is_ok() {
            // Only another spelling of the same time with the same signature among its own may pass.
            let (t0, right) = webhook::tiktok_header(&headers[0].1).expect("what sign writes is read");
            let read = webhook::tiktok_header(&value);
            assert!(read.as_ref().is_some_and(|(t, s)| *t == t0 && s.contains(&right[0])), "a changed header passed: {value:?}");
        }
    });
}
