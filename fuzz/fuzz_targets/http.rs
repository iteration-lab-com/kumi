//! Coverage-guided fuzzing of the request parser, paths and chunked bodies. The properties
//! are the ones the ordinary tests check (`crates/kumi-rt/tests/fuzz_http.rs`); here
//! libFuzzer chooses the bytes.
#![no_main]
use kumi_rt::run::Rng;
use libfuzzer_sys::fuzz_target;

#[allow(dead_code, unused_imports)]
#[path = "../../crates/kumi-rt/tests/fuzz_http.rs"]
mod props;

fuzz_target!(|data: &[u8]| {
    // How the bytes are cut into reads depends on the bytes alone, so a finding repeats.
    let mut rng = Rng::new(data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)));
    props::any_request_bytes(&mut rng, data);
    props::any_chunked_bytes(&mut rng, data, [0, 7, 64, 1000][data.len() % 4]);
    if let Ok(text) = std::str::from_utf8(data) {
        props::any_path(text);
    }
});
