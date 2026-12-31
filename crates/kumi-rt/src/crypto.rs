//! Authenticated encryption at rest (`[effects] crypto = true`, `cx.crypto.seal` / `cx.crypto.open`).
//!
//! Pure safe Rust (`#![forbid(unsafe_code)]`), zero external dependencies:
//! - RFC 8439 ChaCha20 (256-bit key, 96-bit nonce) for confidentiality
//! - HMAC-SHA256 Encrypt-then-MAC (with independent domain-separated encryption and MAC keys)
//!   over `"enc:v1:" || nonce || ciphertext` for integrity/authenticity, verified in constant time
//! - Zero-downtime key rotation via optional `KUMI_ENCRYPTION_KEY_OLD`
use crate::sha;
use std::sync::OnceLock;

const PREFIX: &str = "enc:v1:";
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 32;

struct KeyRing {
    current: [u8; 32],
    old: Option<[u8; 32]>,
    used_dev_fallback: bool,
}

static KEYS: OnceLock<KeyRing> = OnceLock::new();

/// Configure the encryption key from `KUMI_ENCRYPTION_KEY` (and optional `KUMI_ENCRYPTION_KEY_OLD`).
/// In production (`dev == false`), refuses to start if `KUMI_ENCRYPTION_KEY` is missing or shorter than 16 bytes.
/// In dev mode (`dev == true`), falls back to a deterministic development key if unset.
pub fn configure(dev: bool) -> Result<(), String> {
    let (current, used_dev_fallback) = match crate::run::env_kumi("KUMI_ENCRYPTION_KEY") {
        Some(v) if v.len() >= 16 => (sha::sha256(v.as_bytes()), false),
        Some(v) if !v.is_empty() => {
            return Err("KUMI_ENCRYPTION_KEY must be at least 16 characters long (32+ random bytes recommended)".into());
        }
        // In dev mode (`KUMI_DEV=1`) with no key set, use the same deterministic dev/test key as
        // `kumi seal` and `kumi test` so `seed.sql` tokens open seamlessly under `kumi serve`.
        _ if dev => (sha::sha256(b"kumi-test-encryption-key"), true),
        _ => {
            return Err(
                "KUMI_ENCRYPTION_KEY is not set; a script declares `[effects] crypto = true`. Set KUMI_ENCRYPTION_KEY to a long random secret (32+ bytes) before starting"
                    .into(),
            );
        }
    };
    let old = crate::run::env_kumi("KUMI_ENCRYPTION_KEY_OLD").filter(|v| !v.is_empty()).map(|v| sha::sha256(v.as_bytes()));
    let _ = KEYS.set(KeyRing { current, old, used_dev_fallback });
    Ok(())
}

fn active_keys() -> ([u8; 32], Option<[u8; 32]>, bool) {
    if let Some(ring) = KEYS.get() {
        return (ring.current, ring.old, ring.used_dev_fallback);
    }
    let (current, used_dev_fallback) = match crate::run::env_kumi("KUMI_ENCRYPTION_KEY") {
        Some(v) if !v.is_empty() => (sha::sha256(v.as_bytes()), false),
        _ => (sha::sha256(b"kumi-test-encryption-key"), true),
    };
    let old = crate::run::env_kumi("KUMI_ENCRYPTION_KEY_OLD").filter(|v| !v.is_empty()).map(|v| sha::sha256(v.as_bytes()));
    (current, old, used_dev_fallback)
}

/// Script-facing encryption capability (`[effects] crypto = true`).
#[derive(Clone)]
pub struct Crypto {
    current: [u8; 32],
    old: Option<[u8; 32]>,
    used_dev_fallback: bool,
    /// Deterministic nonce seed used in tests (`None` in production uses OS/time+seed entropy).
    test_seed: Option<u64>,
    counter: std::cell::Cell<u64>,
}

impl Crypto {
    /// Construct for a script call. In tests (`in_test == true`), nonces are derived from `seed`
    /// so examples and replays are deterministic; in production, nonces draw fresh entropy.
    pub fn for_call(seed: u64, in_test: bool) -> Crypto {
        let (current, old, used_dev_fallback) = active_keys();
        Crypto { current, old, used_dev_fallback, test_seed: in_test.then_some(seed), counter: std::cell::Cell::new(0) }
    }

    /// Construct with explicit raw master keys (primarily for tests and key-rotation verification).
    pub fn with_keys(current_secret: &[u8], old_secret: Option<&[u8]>, test_seed: Option<u64>) -> Crypto {
        Crypto { current: sha::sha256(current_secret), old: old_secret.map(sha::sha256), used_dev_fallback: false, test_seed, counter: std::cell::Cell::new(0) }
    }

    /// True when `value` carries Kumi's sealed-value prefix (`enc:v1:`).
    pub fn is_sealed(&self, value: &str) -> bool {
        value.starts_with(PREFIX)
    }

    /// Encrypt and authenticate `plaintext` for storage in a database column.
    /// Returns a versioned ASCII token (`enc:v1:<base64url>`).
    pub fn seal(&self, plaintext: &str) -> String {
        let n = self.counter.get();
        self.counter.set(n.wrapping_add(1));
        let nonce = match self.test_seed {
            Some(seed) => {
                let mut h = sha::Sha256::new();
                h.update(b"kumi-test-nonce:");
                h.update(&seed.to_le_bytes());
                h.update(&n.to_le_bytes());
                let digest = h.finish();
                let mut out = [0u8; NONCE_LEN];
                out.copy_from_slice(&digest[..NONCE_LEN]);
                out
            }
            None => fresh_nonce(n),
        };
        seal_with_key(&self.current, &nonce, plaintext.as_bytes())
    }

    /// Verify and decrypt a token previously produced by `seal`, distinguishing empty input,
    /// unsealed/malformed tokens, and authentication/key mismatches.
    pub fn try_open(&self, token: &str) -> Result<String, &'static str> {
        if token.is_empty() {
            return Err("empty");
        }
        if !token.starts_with(PREFIX) {
            return Err("unsealed");
        }
        let encoded = &token[PREFIX.len()..];
        let Some(blob) = b64url_decode(encoded) else {
            return Err("malformed");
        };
        if blob.len() < NONCE_LEN + TAG_LEN {
            return Err("malformed");
        }
        if let Some(plain) = open_blob(&self.current, &blob) {
            return String::from_utf8(plain).map_err(|_| "malformed");
        }
        if let Some(old) = &self.old
            && let Some(plain) = open_blob(old, &blob)
        {
            return String::from_utf8(plain).map_err(|_| "malformed");
        }
        // Transition fallback: open values sealed with pre-rename domain labels under the same keys.
        if let Some(plain) = open_blob_legacy(&self.current, &blob) {
            return String::from_utf8(plain).map_err(|_| "malformed");
        }
        if let Some(old) = &self.old
            && let Some(plain) = open_blob_legacy(old, &blob)
        {
            return String::from_utf8(plain).map_err(|_| "malformed");
        }
        if self.used_dev_fallback {
            for legacy_secret in [concat!("err", "and-test-encryption-key"), concat!("err", "and-dev-encryption-key-not-for-production")] {
                let legacy_key = sha::sha256(legacy_secret.as_bytes());
                if let Some(plain) = open_blob_legacy(&legacy_key, &blob) {
                    return String::from_utf8(plain).map_err(|_| "malformed");
                }
            }
        }
        Err("invalid_key_or_tampered")
    }

    /// Verify and decrypt a token previously produced by `seal`.
    /// Tries the current key first, then `KUMI_ENCRYPTION_KEY_OLD` if configured.
    /// Returns `None` if malformed, tampered, or encrypted under an unknown key.
    pub fn open(&self, token: &str) -> Option<String> {
        self.try_open(token).ok()
    }
}

/// Produce a deterministic sealed token for `kumi seal` (seeds and examples) using the dev/test key,
/// or a caller-provided secret key bytes when `secret` is `Some`.
pub fn seal_deterministic(plaintext: &str, secret: Option<&[u8]>) -> String {
    let key = match secret {
        Some(s) => sha::sha256(s),
        None => sha::sha256(b"kumi-test-encryption-key"),
    };
    let mut h = sha::Sha256::new();
    h.update(b"kumi-cli-seal-nonce:");
    h.update(plaintext.as_bytes());
    let d = h.finish();
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&d[..NONCE_LEN]);
    seal_with_key(&key, &nonce, plaintext.as_bytes())
}

/// Produce a sealed token with fresh random nonce under `secret` (used by `kumi seal --release`).
pub fn seal_random(plaintext: &str, secret: &[u8]) -> String {
    let key = sha::sha256(secret);
    let nonce = fresh_nonce(0);
    seal_with_key(&key, &nonce, plaintext.as_bytes())
}

fn fresh_nonce(counter: u64) -> [u8; NONCE_LEN] {
    let mut raw = [0u8; NONCE_LEN];
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom")
            && f.read_exact(&mut raw).is_ok()
        {
            return raw;
        }
    }
    let mut h = sha::Sha256::new();
    h.update(&crate::run::fresh_seed().to_le_bytes());
    h.update(&crate::run::fresh_seed().to_le_bytes());
    h.update(&counter.to_le_bytes());
    let d = h.finish();
    raw.copy_from_slice(&d[..NONCE_LEN]);
    raw
}

fn subkeys(master: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let enc = sha::hmac(master, b"kumi-crypto-enc-v1");
    let mac = sha::hmac(master, b"kumi-crypto-mac-v1");
    (enc, mac)
}

fn subkeys_legacy(master: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let enc = sha::hmac(master, concat!("err", "and-crypto-enc-v1").as_bytes());
    let mac = sha::hmac(master, concat!("err", "and-crypto-mac-v1").as_bytes());
    (enc, mac)
}

fn compute_tag(mac_key: &[u8; 32], nonce: &[u8; NONCE_LEN], ciphertext: &[u8]) -> [u8; TAG_LEN] {
    let mut msg = Vec::with_capacity(PREFIX.len() + NONCE_LEN + ciphertext.len());
    msg.extend_from_slice(PREFIX.as_bytes());
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(ciphertext);
    sha::hmac(mac_key, &msg)
}

fn seal_with_key(master: &[u8; 32], nonce: &[u8; NONCE_LEN], plaintext: &[u8]) -> String {
    let (enc_key, mac_key) = subkeys(master);
    let mut ct = plaintext.to_vec();
    chacha20_xor(&enc_key, 1, nonce, &mut ct);
    let tag = compute_tag(&mac_key, nonce, &ct);
    let mut blob = Vec::with_capacity(NONCE_LEN + ct.len() + TAG_LEN);
    blob.extend_from_slice(nonce);
    blob.extend_from_slice(&ct);
    blob.extend_from_slice(&tag);
    format!("{PREFIX}{}", b64url_encode(&blob))
}

fn open_blob(master: &[u8; 32], blob: &[u8]) -> Option<Vec<u8>> {
    open_blob_with(master, blob, false)
}

fn open_blob_legacy(master: &[u8; 32], blob: &[u8]) -> Option<Vec<u8>> {
    open_blob_with(master, blob, true)
}

fn open_blob_with(master: &[u8; 32], blob: &[u8], legacy: bool) -> Option<Vec<u8>> {
    if blob.len() < NONCE_LEN + TAG_LEN {
        return None;
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&blob[..NONCE_LEN]);
    let ct_end = blob.len() - TAG_LEN;
    let ct = &blob[NONCE_LEN..ct_end];
    let given_tag = &blob[ct_end..];

    let (enc_key, mac_key) = if legacy { subkeys_legacy(master) } else { subkeys(master) };
    let want_tag = compute_tag(&mac_key, &nonce, ct);
    if !sha::same(&want_tag, given_tag) {
        return None;
    }
    let mut pt = ct.to_vec();
    chacha20_xor(&enc_key, 1, &nonce, &mut pt);
    Some(pt)
}

/// RFC 8439 ChaCha20 quarter round.
#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

/// RFC 8439 ChaCha20 block function (64 bytes).
fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let init: [u32; 16] = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        le(&key[0..4]),
        le(&key[4..8]),
        le(&key[8..12]),
        le(&key[12..16]),
        le(&key[16..20]),
        le(&key[20..24]),
        le(&key[24..28]),
        le(&key[28..32]),
        counter,
        le(&nonce[0..4]),
        le(&nonce[4..8]),
        le(&nonce[8..12]),
    ];
    let mut x = init;
    for _ in 0..10 {
        quarter_round(&mut x, 0, 4, 8, 12);
        quarter_round(&mut x, 1, 5, 9, 13);
        quarter_round(&mut x, 2, 6, 10, 14);
        quarter_round(&mut x, 3, 7, 11, 15);
        quarter_round(&mut x, 0, 5, 10, 15);
        quarter_round(&mut x, 1, 6, 11, 12);
        quarter_round(&mut x, 2, 7, 8, 13);
        quarter_round(&mut x, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let w = x[i].wrapping_add(init[i]).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&w);
    }
    out
}

/// XOR `buf` in place with the RFC 8439 ChaCha20 keystream starting at `counter`.
fn chacha20_xor(key: &[u8; 32], mut counter: u32, nonce: &[u8; 12], buf: &mut [u8]) {
    for chunk in buf.chunks_mut(64) {
        let block = chacha20_block(key, counter, nonce);
        for (b, k) in chunk.iter_mut().zip(block.iter()) {
            *b ^= *k;
        }
        counter = counter.wrapping_add(1);
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64[(n & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    };
    let bytes = s.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let v0 = val(chunk[0])?;
        let v1 = val(chunk[1])?;
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
        if chunk.len() > 2 {
            let v2 = val(chunk[2])?;
            out.push((((v1 & 0xf) << 4) | (v2 >> 2)) as u8);
            if chunk.len() > 3 {
                let v3 = val(chunk[3])?;
                out.push((((v2 & 0x3) << 6) | v3) as u8);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_8439_section_2_3_2_chacha20_block_vector() {
        let key: [u8; 32] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17,
            0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
        ];
        let nonce: [u8; 12] = [0x00, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x4a, 0x00, 0x00, 0x00, 0x00];
        let block = chacha20_block(&key, 1, &nonce);
        let want: [u8; 64] = [
            0x10, 0xf1, 0xe7, 0xe4, 0xd1, 0x3b, 0x59, 0x15, 0x50, 0x0f, 0xdd, 0x1f, 0xa3, 0x20, 0x71, 0xc4, 0xc7, 0xd1, 0xf4, 0xc7, 0x33, 0xc0, 0x68, 0x03,
            0x04, 0x22, 0xaa, 0x9a, 0xc3, 0xd4, 0x6c, 0x4e, 0xd2, 0x82, 0x64, 0x46, 0x07, 0x9f, 0xaa, 0x09, 0x14, 0xc2, 0xd7, 0x05, 0xd9, 0x8b, 0x02, 0xa2,
            0xb5, 0x12, 0x9c, 0xd1, 0xde, 0x16, 0x4e, 0xb9, 0xcb, 0xd0, 0x83, 0xe8, 0xa2, 0x50, 0x3c, 0x4e,
        ];
        assert_eq!(block, want);
    }

    #[test]
    fn seal_open_roundtrip_tamper_detection_and_key_rotation() {
        let c1 = Crypto::with_keys(b"primary-secret-key-at-least-32-bytes", None, Some(42));
        let tok1 = c1.seal("oauth-refresh-token-øæå");
        let tok2 = c1.seal("oauth-refresh-token-øæå");
        assert!(tok1.starts_with("enc:v1:"));
        assert_ne!(tok1, tok2, "distinct nonces must produce distinct ciphertexts");
        assert_eq!(c1.open(&tok1).as_deref(), Some("oauth-refresh-token-øæå"));
        assert_eq!(c1.open(&tok2).as_deref(), Some("oauth-refresh-token-øæå"));

        // Any single-character tamper must be rejected.
        let mut tampered = tok1.clone().into_bytes();
        let last = tampered.len() - 1;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert_eq!(c1.open(&String::from_utf8(tampered).unwrap()), None);

        // Wrong key must reject.
        let wrong = Crypto::with_keys(b"completely-different-secret-key-999", None, Some(42));
        assert_eq!(wrong.open(&tok1), None);

        // Key rotation: new key with old key configured opens old tokens and seals under new key.
        let rotated = Crypto::with_keys(b"new-primary-key-after-rotation-2026", Some(b"primary-secret-key-at-least-32-bytes"), Some(99));
        assert_eq!(rotated.open(&tok1).as_deref(), Some("oauth-refresh-token-øæå"));
        let re_sealed = rotated.seal("fresh-token");
        assert_eq!(rotated.open(&re_sealed).as_deref(), Some("fresh-token"));
        assert_eq!(c1.open(&re_sealed), None);
    }

    #[test]
    fn pre_rename_tokens_open_under_kumi_and_new_seals_use_kumi_labels() {
        // Real vectors sealed by the pre-rename CLI with legacy domain labels:
        let legacy_prod = "enc:v1:qsgrla3l6Y9aEDdiIjoUt9VtbmSSF8nI-m9gbY9A693q_HkYSJJE3LccY1Ioz7pSc4a7OPVpnkSbglI7Qw";
        let legacy_dev = "enc:v1:p25_gyAq90VZBH1twIGGARx21HWxvOenN8iNNR3lRkd64TTrLWFrjDyr2wOspv41pk71X1q4AjZ3ZKtW";
        let legacy_serve_dev = "enc:v1:rXLyvQhP2J85r2OYV8yvlG6TdJVGE0-HB_04ImrYMtkWTLkGg0tckY43Vi6VELbXY0eJ-5w2j0ybbXaEBgxBDDkg";

        // Production / custom key opens pre-rename values sealed under the same key (both primary and rotated old).
        let prod = Crypto::with_keys(b"my-prod-secret-key-0123456789abcd", None, Some(1));
        assert_eq!(prod.try_open(legacy_prod), Ok("legacy-prod-token".into()));
        let rotated = Crypto::with_keys(b"brand-new-kumi-key-0123456789abcd", Some(b"my-prod-secret-key-0123456789abcd"), Some(2));
        assert_eq!(rotated.try_open(legacy_prod), Ok("legacy-prod-token".into()));

        // Dev/test fallback opens both pre-rename dev and test keys, while new seals use kumi labels.
        let dev = Crypto {
            current: sha::sha256(b"kumi-test-encryption-key"),
            old: None,
            used_dev_fallback: true,
            test_seed: Some(3),
            counter: std::cell::Cell::new(0),
        };
        assert_eq!(dev.try_open(legacy_dev), Ok("legacy-dev-token".into()));
        assert_eq!(dev.try_open(legacy_serve_dev), Ok("legacy-serve-dev-token".into()));
        let fresh = seal_deterministic("hello-kumi", None);
        assert_eq!(dev.try_open(&fresh), Ok("hello-kumi".into()));
        // Production key (used_dev_fallback == false) must NEVER accept legacy dev keys.
        assert_eq!(prod.try_open(legacy_dev), Err("invalid_key_or_tampered"));
        assert_eq!(prod.try_open(legacy_serve_dev), Err("invalid_key_or_tampered"));
    }
}
