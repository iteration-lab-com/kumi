//! Coverage-guided fuzzing of the lexer and the token rules for `body.rs`. The properties
//! are the ones the ordinary tests check (`crates/kumi/tests/fuzz_body.rs`). The bytes are
//! used twice: as a body, and as the choices of the three generators that know which of
//! their words are code.
#![no_main]
use kumi_rt::run::Rng;
use libfuzzer_sys::fuzz_target;

// `body.rs` names `crate::diag`.
#[allow(dead_code)]
#[path = "../../crates/kumi/src/diag.rs"]
mod diag;

#[allow(dead_code, unused_imports)]
#[path = "../../crates/kumi/tests/fuzz_body.rs"]
mod props;

fuzz_target!(|data: &[u8]| {
    props::any_body_bytes(data);
    let mut rng = Rng::new(data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)));
    props::hidden_words_stay_hidden(&mut rng);
    props::exposed_words_are_seen(&mut rng);
    props::whatever_passes_holds_nothing_banned(&mut rng);
});
