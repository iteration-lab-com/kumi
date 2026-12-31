//! Password hashing: scrypt (RFC 7914) over this crate's own SHA-256, and the capability a
//! script gets with `[effects] password = true`.
//!
//! A stored hash says how it was made, in the PHC string form:
//!
//! ```text
//! $scrypt$ln=15,r=8,p=1$<salt, base64 without padding>$<32 bytes, base64 without padding>
//! ```
//!
//! `ln` is the base-2 logarithm of scrypt's N. Verifying reads the cost from the stored
//! string, so hashes made at an older, lower cost keep verifying after the cost is raised
//! (`KUMI_PASSWORD_COST`), and `Password::outdated` tells which ones to make again.
use crate::run::Rng;
use crate::sha::{hmac, same};

/// `ln` for new hashes unless `KUMI_PASSWORD_COST` says otherwise: N = 2^15 blocks of 1 KiB,
/// 32 MiB for the time of one call.
pub const DEFAULT_LN: u8 = 15;
/// `ln` in tests (`kumi test`): 16 KiB, a few microseconds. A script's own code is the same
/// in tests; what differs is this number, which is the server's setting and not the script's.
pub const TEST_LN: u8 = 4;
const R: u32 = 8;
const P: u32 = 1;
/// What verifying accepts from a stored string. The memory one call takes is `128 * r * 2^ln`
/// bytes, so these bound it at 2 GiB whatever the database holds.
const MAX_LN: u8 = 20;
const MAX_R: u32 = 16;
const MAX_P: u32 = 16;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;

/// PBKDF2-HMAC-SHA-256 (RFC 8018).
pub fn pbkdf2(password: &[u8], salt: &[u8], iterations: u32, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 32);
    let mut block = 1u32;
    while out.len() < len {
        let mut msg = salt.to_vec();
        msg.extend_from_slice(&block.to_be_bytes());
        let mut u = hmac(password, &msg);
        let mut t = u;
        for _ in 1..iterations {
            u = hmac(password, &u);
            for (a, b) in t.iter_mut().zip(u) {
                *a ^= b;
            }
        }
        out.extend_from_slice(&t);
        block = block.wrapping_add(1);
    }
    out.truncate(len);
    out
}

/// The Salsa20/8 core, on one 64-byte block read as sixteen little-endian words.
fn salsa8(b: &mut [u32; 16]) {
    let mut x = *b;
    macro_rules! qr {
        ($a:expr, $b:expr, $c:expr, $d:expr) => {
            x[$b] ^= x[$a].wrapping_add(x[$d]).rotate_left(7);
            x[$c] ^= x[$b].wrapping_add(x[$a]).rotate_left(9);
            x[$d] ^= x[$c].wrapping_add(x[$b]).rotate_left(13);
            x[$a] ^= x[$d].wrapping_add(x[$c]).rotate_left(18);
        };
    }
    for _ in 0..4 {
        qr!(0, 4, 8, 12);
        qr!(5, 9, 13, 1);
        qr!(10, 14, 2, 6);
        qr!(15, 3, 7, 11);
        qr!(0, 1, 2, 3);
        qr!(5, 6, 7, 4);
        qr!(10, 11, 8, 9);
        qr!(15, 12, 13, 14);
    }
    for (o, v) in b.iter_mut().zip(x) {
        *o = o.wrapping_add(v);
    }
}

/// scryptBlockMix: `input` and `out` hold `2 * r` blocks of sixteen words.
fn block_mix(input: &[u32], out: &mut [u32], r: usize) {
    let mut x = [0u32; 16];
    x.copy_from_slice(&input[(2 * r - 1) * 16..]);
    // scrypt's inner loops stay as they were measured: `as_chunks` is another code path.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for (i, block) in input.chunks_exact(16).enumerate() {
        for (a, b) in x.iter_mut().zip(block) {
            *a ^= b;
        }
        salsa8(&mut x);
        // Even blocks first, then the odd ones.
        let at = if i % 2 == 0 { i / 2 } else { r + i / 2 };
        out[at * 16..at * 16 + 16].copy_from_slice(&x);
    }
}

/// scryptROMix on one chunk of `128 * r` bytes, with `v` as the `n` blocks of memory.
fn ro_mix(chunk: &mut [u8], v: &mut [u32], n: usize, r: usize) {
    let words = 32 * r;
    // scrypt's inner loops stay as they were measured: `as_chunks` is another code path.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    let mut x: Vec<u32> = chunk.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let mut y = vec![0u32; words];
    for slot in v.chunks_exact_mut(words) {
        slot.copy_from_slice(&x);
        block_mix(&x, &mut y, r);
        std::mem::swap(&mut x, &mut y);
    }
    for _ in 0..n {
        // Integerify: the first word of the last block; n is a power of two of at most 2^20.
        let j = x[words - 16] as usize & (n - 1);
        for (a, b) in x.iter_mut().zip(&v[j * words..(j + 1) * words]) {
            *a ^= b;
        }
        block_mix(&x, &mut y, r);
        std::mem::swap(&mut x, &mut y);
    }
    // scrypt's inner loops stay as they were measured: `as_chunks` is another code path.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for (b, w) in chunk.chunks_exact_mut(4).zip(&x) {
        b.copy_from_slice(&w.to_le_bytes());
    }
}

/// scrypt with N = 2^ln (RFC 7914). `ln` is 1 to 20, `r` and `p` at least 1.
pub fn scrypt(password: &[u8], salt: &[u8], ln: u8, r: u32, p: u32, len: usize) -> Vec<u8> {
    let (n, r) = (1usize << ln, r as usize);
    let mut b = pbkdf2(password, salt, 1, p as usize * 128 * r);
    let mut v = vec![0u32; n * 32 * r];
    for chunk in b.chunks_exact_mut(128 * r) {
        ro_mix(chunk, &mut v, n, r);
    }
    pbkdf2(password, &b, 1, len)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 4 / 3 + 3);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            s.push(B64[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    s
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for c in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, ch) in c.iter().enumerate() {
            n |= (B64.iter().position(|x| x == ch)? as u32) << (18 - 6 * i);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
    }
    Some(out)
}

/// A stored hash, taken apart.
struct Stored {
    ln: u8,
    r: u32,
    p: u32,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

fn parse(stored: &str) -> Option<Stored> {
    let mut parts = stored.strip_prefix("$scrypt$")?.split('$');
    let (params, salt, hash) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let mut p3 = params.split(',');
    let ln: u8 = p3.next()?.strip_prefix("ln=")?.parse().ok()?;
    let r: u32 = p3.next()?.strip_prefix("r=")?.parse().ok()?;
    let p: u32 = p3.next()?.strip_prefix("p=")?.parse().ok()?;
    if p3.next().is_some() || !(1..=MAX_LN).contains(&ln) || !(1..=MAX_R).contains(&r) || !(1..=MAX_P).contains(&p) {
        return None;
    }
    let (salt, hash) = (unb64(salt)?, unb64(hash)?);
    if hash.len() < 16 || hash.len() > 64 || salt.len() > 64 {
        return None;
    }
    Some(Stored { ln, r, p, salt, hash })
}

/// Hash `password` with `salt` at cost `ln`, as the string to store.
pub fn hash_with(password: &str, salt: &[u8], ln: u8) -> String {
    let ln = ln.clamp(1, MAX_LN);
    format!("$scrypt$ln={ln},r={R},p={P}${}${}", b64(salt), b64(&scrypt(password.as_bytes(), salt, ln, R, P, HASH_LEN)))
}

/// Whether `password` is the one `stored` was made from. A string that is not a hash this
/// module wrote (an empty column, another scheme) verifies as false. The comparison takes the
/// same time wherever the two differ.
pub fn verify(password: &str, stored: &str) -> bool {
    match parse(stored) {
        Some(s) => same(&scrypt(password.as_bytes(), &s.salt, s.ln, s.r, s.p, s.hash.len()), &s.hash),
        None => false,
    }
}

/// `KUMI_PASSWORD_COST`: `ln` for new hashes, 10 to 20. Read once.
pub fn cost() -> u8 {
    static LN: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *LN.get_or_init(|| cost_setting().unwrap_or(DEFAULT_LN))
}

/// The setting as the server reads it at start: an error says what to write instead.
pub fn cost_setting() -> Result<u8, String> {
    match std::env::var("KUMI_PASSWORD_COST") {
        Err(_) => Ok(DEFAULT_LN),
        Ok(v) => match v.trim().parse::<u8>() {
            Ok(n) if (10..=MAX_LN).contains(&n) => Ok(n),
            _ => Err(format!(
                "KUMI_PASSWORD_COST={v} is not a cost this server knows. It is the base-2 logarithm of scrypt's N, a whole number from 10 to {MAX_LN}; {DEFAULT_LN} unless set (32 MiB per hash), and each step up doubles the memory and the time."
            )),
        },
    }
}

/// The password capability: `cx.password`, given to a script that declares
/// `[effects] password = true`.
pub struct Password {
    rng: Rng,
    ln: u8,
}

impl Password {
    /// `seed` is the call's seed. `test` is true in a test build, where the cost is `TEST_LN`.
    pub fn new(seed: u64, test: bool) -> Password {
        // Its own generator, so that hashing a password does not move `cx.rng` along.
        Password { rng: Rng::new(seed ^ 0x70A5_5C0D_E5A1_7ED5), ln: if test { TEST_LN } else { cost() } }
    }

    /// The string to store for `password`: never the password itself. The salt comes from
    /// the call's seed, so a call replays to the same string.
    pub fn hash(&mut self, password: &str) -> String {
        let mut salt = [0u8; SALT_LEN];
        salt[..8].copy_from_slice(&self.rng.next().to_le_bytes());
        salt[8..].copy_from_slice(&self.rng.next().to_le_bytes());
        hash_with(password, &salt, self.ln)
    }

    /// Whether `password` is the one `hash` was made from.
    pub fn verify(&self, password: &str, hash: &str) -> bool {
        verify(password, hash)
    }

    /// For the caller who names an account that does not exist: does the work of a `verify`
    /// at today's cost and answers false, so that "no such user" takes as long as "wrong
    /// password" and the two cannot be told apart by the clock.
    pub fn verify_absent(&self, password: &str) -> bool {
        let _ = scrypt(password.as_bytes(), &[0u8; SALT_LEN], self.ln, R, P, HASH_LEN);
        false
    }

    /// True when `hash` was made at a lower cost than new hashes get (or is not a hash at
    /// all): after a successful `verify`, store `hash(password)` in its place.
    pub fn outdated(&self, hash: &str) -> bool {
        parse(hash).is_none_or(|s| s.ln < self.ln || s.r < R || s.p < P)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sha::hex;

    #[test]
    fn pbkdf2_matches_the_published_vectors() {
        // RFC 7914, section 11.
        assert_eq!(
            hex(&pbkdf2(b"passwd", b"salt", 1, 64)),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783"
        );
        assert_eq!(
            hex(&pbkdf2(b"Password", b"NaCl", 80000, 64)),
            "4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56a1d425a1225833549adb841b51c9b3176a272bdebba1d078478f62b397f33c8d"
        );
    }

    #[test]
    fn salsa20_8_matches_the_published_vector() {
        // RFC 7914, section 8.
        let input = "7e879a214f3ec9867ca940e641718f26baee555b8c61c1b50df846116dcd3b1dee24f319df9b3d8514121e4b5ac5aa3276021d2909c74829edebc68db8b8c25e";
        let want = "a41f859c6608cc993b81cacb020cef05044b2181a2fd337dfd7b1c6396682f29b4393168e3c9e6bcfe6bc5b7a06d96bae424cc102c91745c24ad673dc7618f81";
        let bytes: Vec<u8> = (0..64).map(|i| u8::from_str_radix(&input[i * 2..i * 2 + 2], 16).unwrap()).collect();
        let mut words = [0u32; 16];
        // scrypt's inner loops stay as they were measured: `as_chunks` is another code path.
        #[allow(clippy::chunks_exact_to_as_chunks)]
        for (w, b) in words.iter_mut().zip(bytes.chunks_exact(4)) {
            *w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        }
        salsa8(&mut words);
        let out: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        assert_eq!(hex(&out), want);
    }

    #[test]
    fn scrypt_matches_the_published_vectors() {
        // RFC 7914, section 12: the first three of its four (the fourth takes 1 GiB).
        assert_eq!(
            hex(&scrypt(b"", b"", 4, 1, 1, 64)),
            "77d6576238657b203b19ca42c18a0497f16b4844e3074ae8dfdffa3fede21442fcd0069ded0948f8326a753a0fc81f17e8d3e0fb2e0d3628cf35e20c38d18906"
        );
        assert_eq!(
            hex(&scrypt(b"password", b"NaCl", 10, 8, 16, 64)),
            "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640"
        );
        assert_eq!(
            hex(&scrypt(b"pleaseletmein", b"SodiumChloride", 14, 8, 1, 64)),
            "7023bdcb3afd7348461c06cd81fd38ebfda8fbba904f8e3ea9b543f6545da1f2d5432955613f0fcf62d49705242a9af9e61e85dc0d651e40dfcf017b45575887"
        );
    }

    #[test]
    fn base64_goes_there_and_back_at_every_length() {
        assert_eq!(b64(b"hello"), "aGVsbG8");
        for len in 0..40usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(unb64(&b64(&bytes)).unwrap(), bytes);
        }
        assert!(unb64("a").is_none() && unb64("ab=c").is_none() && unb64("a b").is_none());
    }

    #[test]
    fn a_hash_verifies_its_own_password_and_no_other() {
        let mut p = Password::new(7, true);
        let h = p.hash("correct horse");
        assert!(h.starts_with("$scrypt$ln=4,r=8,p=1$"), "{h}");
        assert!(p.verify("correct horse", &h));
        assert!(!p.verify("correct horsf", &h) && !p.verify("", &h));
        // The same call (the same seed) gives the same string; the next hash has another salt.
        assert_eq!(Password::new(7, true).hash("correct horse"), h);
        assert_ne!(p.hash("correct horse"), h);
        assert_ne!(Password::new(8, true).hash("correct horse"), h);
        assert!(!p.verify_absent("correct horse"));
    }

    #[test]
    fn what_is_not_a_hash_verifies_as_false() {
        let h = hash_with("pw", b"0123456789abcdef", 4);
        for bad in [
            "",
            "pw",
            "$scrypt$",
            "$argon2id$v=19$m=65536,t=3,p=4$c2FsdA$aGFzaA",
            "$scrypt$ln=0,r=8,p=1$c2FsdA$aGVsbG8gd29ybGQgaGVsbG8gd29ybGQ",
            "$scrypt$ln=21,r=8,p=1$c2FsdA$aGVsbG8gd29ybGQgaGVsbG8gd29ybGQ",
            "$scrypt$ln=4,r=99,p=1$c2FsdA$aGVsbG8gd29ybGQgaGVsbG8gd29ybGQ",
            "$scrypt$ln=4,r=8$c2FsdA$aGVsbG8gd29ybGQgaGVsbG8gd29ybGQ",
            "$scrypt$ln=4,r=8,p=1$c2FsdA$",
        ] {
            assert!(!verify("pw", bad), "{bad}");
        }
        assert!(verify("pw", &h));
        // One changed character anywhere in the stored hash is another hash.
        let mut wrong = h.clone().into_bytes();
        let last = wrong.len() - 1;
        wrong[last] = if wrong[last] == b'A' { b'B' } else { b'A' };
        assert!(!verify("pw", std::str::from_utf8(&wrong).unwrap()));
    }

    #[test]
    fn a_hash_made_at_a_lower_cost_still_verifies_and_is_reported_outdated() {
        let old = hash_with("pw", b"0123456789abcdef", 3);
        let now = Password { rng: Rng::new(1), ln: 5 };
        assert!(now.verify("pw", &old) && now.outdated(&old));
        let mut now = now;
        let new = now.hash("pw");
        assert!(now.verify("pw", &new) && !now.outdated(&new));
        assert!(now.outdated("") && now.outdated("not a hash"));
    }
}
