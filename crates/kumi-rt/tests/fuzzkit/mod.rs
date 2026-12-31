//! What the fuzz targets of this workspace share (`tests/fuzz_*.rs` in both crates).
//!
//! A fuzz target is an ordinary test: a generator of hostile inputs driven by the runtime's
//! own seeded random numbers (`kumi_rt::run::Rng`), a fixed number of cases, and properties
//! that must hold for every case. Nothing here needs a nightly compiler or an external tool.
//!
//! - The cases are the same on every run: the seed is fixed unless `KUMI_FUZZ_SEED` says
//!   otherwise (`KUMI_FUZZ_SEED=12345`, or `KUMI_FUZZ_SEED=random` for a new one each run).
//! - `KUMI_FUZZ_CASES=<n>` runs every target with that many cases, for a long run:
//!   `KUMI_FUZZ_SEED=random KUMI_FUZZ_CASES=2000000 cargo test --release --test fuzz_http`.
//! - A failure prints the target, the case, the seed, the input under test and the command
//!   that runs it again.
//!
//! A bug a target finds is fixed where it lives and kept as a named test next to the target.
#![allow(dead_code)]

use kumi_rt::run::Rng;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

thread_local! {
    /// The input the running case is looking at, for the failure report.
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The seed of a run: fixed, so that a run can be repeated, unless the environment gives one.
pub fn seed() -> u64 {
    match std::env::var("KUMI_FUZZ_SEED") {
        Ok(v) if v == "random" => kumi_rt::run::fresh_seed(),
        Ok(v) => v.parse().unwrap_or_else(|_| panic!("KUMI_FUZZ_SEED must be a whole number or `random`, got {v:?}")),
        Err(_) => 0x00E2_2A4D_F022,
    }
}

/// How many cases a target runs: its own number, or `KUMI_FUZZ_CASES`.
pub fn cases(default: usize) -> usize {
    match std::env::var("KUMI_FUZZ_CASES") {
        Ok(v) => v.parse().unwrap_or_else(|_| panic!("KUMI_FUZZ_CASES must be a whole number, got {v:?}")),
        Err(_) => default,
    }
}

/// Say which input the case is about to use. Printed when the case fails, also when the
/// failure is a panic inside the code under test.
pub fn input(bytes: &[u8]) {
    INPUT.with(|i| {
        let mut i = i.borrow_mut();
        i.clear();
        i.extend_from_slice(bytes);
    });
}

/// Bytes as a Rust byte string literal, so a failing input can be pasted into a test.
pub fn show(bytes: &[u8]) -> String {
    let mut s = String::from("b\"");
    for &b in bytes.iter().take(4096) {
        match b {
            b'\r' => s.push_str("\\r"),
            b'\n' => s.push_str("\\n"),
            b'\t' => s.push_str("\\t"),
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            0x20..=0x7e => s.push(b as char),
            _ => s.push_str(&format!("\\x{b:02x}")),
        }
    }
    s.push('"');
    if bytes.len() > 4096 {
        s.push_str(&format!(" (the first 4096 of {} bytes)", bytes.len()));
    }
    s
}

/// Run `case` for every case of the target `name`. Each case has its own random stream, so
/// case 4711 is the same input whatever the cases before it did.
pub fn run(name: &str, default_cases: usize, case: impl Fn(&mut Rng)) {
    let (seed, n) = (seed(), cases(default_cases));
    for i in 0..n {
        run_case(name, seed, n, i, &case);
    }
}

fn run_case(name: &str, seed: u64, n: usize, i: usize, case: &impl Fn(&mut Rng)) {
    let mut rng = Rng::new(seed ^ (i as u64).wrapping_mul(0x2545_F491_4F6C_DD1D));
    rng.next();
    input(b"");
    if let Err(panic) = catch_unwind(AssertUnwindSafe(|| case(&mut rng))) {
        let shown = INPUT.with(|i| show(&i.borrow()));
        eprintln!(
            "\nfuzz target `{name}` failed on case {i} of {n}, seed {seed}\n  input: {shown}\n  again: KUMI_FUZZ_SEED={seed} KUMI_FUZZ_CASES={n} cargo test {name}\n"
        );
        resume_unwind(panic);
    }
}

/// `run`, with the cases shared out over a few threads: for targets whose cases mostly wait
/// (for a socket, for another process). Every case is still the same input on every run.
pub fn run_on_threads(name: &str, default_cases: usize, threads: usize, case: impl Fn(&mut Rng) + Sync) {
    let (seed, n) = (seed(), cases(default_cases));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    run_case(name, seed, n, i, &case);
                }
            });
        }
    });
}

/// A number in `0..n` (0 when `n` is 0).
pub fn below(rng: &mut Rng, n: usize) -> usize {
    if n == 0 { 0 } else { (rng.next() % n as u64) as usize }
}

/// True once in `n` times.
pub fn one_in(rng: &mut Rng, n: usize) -> bool {
    below(rng, n) == 0
}

pub fn pick<'a, T: ?Sized>(rng: &mut Rng, from: &[&'a T]) -> &'a T {
    from[below(rng, from.len())]
}

/// Bytes that parsers tend to get wrong.
pub const NASTY: &[u8] = b"\0\r\n\t\x0b\x0c \"'\\/%&=;:,.#?+-_<>{}[]()*!@$^|~`\x7f\x80\xc0\xc3\xa9\xed\xa0\xef\xbf\xbd\xf4\xff0159aAfFzZ";

/// One byte: mostly from the nasty list, sometimes anything.
pub fn byte(rng: &mut Rng) -> u8 {
    if one_in(rng, 4) { rng.next() as u8 } else { NASTY[below(rng, NASTY.len())] }
}

/// Up to `max` bytes of noise.
pub fn noise(rng: &mut Rng, max: usize) -> Vec<u8> {
    (0..below(rng, max + 1)).map(|_| byte(rng)).collect()
}

/// Change `data` the way a broken or hostile sender would: flip, drop, insert, repeat, cut.
pub fn mutate(rng: &mut Rng, data: &mut Vec<u8>) {
    for _ in 0..1 + below(rng, 3) {
        let at = below(rng, data.len() + 1);
        match below(rng, 8) {
            0 if at < data.len() => data[at] ^= 1 << below(rng, 8),
            1 if at < data.len() => data[at] = byte(rng),
            2 if at < data.len() => {
                data.remove(at);
            }
            3 => data.insert(at, byte(rng)),
            4 if at < data.len() => {
                // Repeat a stretch of what is there.
                let len = 1 + below(rng, (data.len() - at).min(24));
                let piece = data[at..at + len].to_vec();
                let to = below(rng, data.len() + 1);
                data.splice(to..to, piece);
            }
            5 => data.truncate(at),
            6 => {
                let piece = noise(rng, 6);
                data.splice(at..at, piece);
            }
            7 if at < data.len() => {
                // Drop a stretch.
                let len = 1 + below(rng, (data.len() - at).min(12));
                data.drain(at..at + len);
            }
            _ => data.insert(at, byte(rng)),
        }
    }
}

/// Cut `data` into pieces at random places, as a network would deliver it.
pub fn pieces<'a>(rng: &mut Rng, data: &'a [u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let len = match below(rng, 4) {
            0 => 1,
            1 => 1 + below(rng, 4),
            2 => 1 + below(rng, 64),
            _ => data.len() - at,
        }
        .min(data.len() - at);
        out.push(&data[at..at + len]);
        at += len;
    }
    out
}
