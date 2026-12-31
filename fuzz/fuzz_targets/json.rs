//! Coverage-guided fuzzing of the JSON reader and writer. The properties are the ones the
//! ordinary tests check (`crates/kumi-rt/tests/fuzz_json.rs`); here libFuzzer chooses the bytes.
#![no_main]
use libfuzzer_sys::fuzz_target;

#[allow(dead_code, unused_imports)]
#[path = "../../crates/kumi-rt/tests/fuzz_json.rs"]
mod props;

fuzz_target!(|data: &[u8]| {
    props::any_json_bytes(data);
});
