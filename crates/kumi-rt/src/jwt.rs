//! Pure-Rust (`#![forbid(unsafe_code)]`), zero-dependency RS256 (RSASSA-PKCS1-v1_5 + SHA-256)
//! JWT verification against a JWKS JSON document.
//!
//! Designed for verifying identity and organization session tokens from providers such as Clerk
//! directly inside Kumi transaction scripts without adding any external cryptography crate.

use crate::db::Val;
use crate::http::{Req, Resp};
use crate::json::{self, Json};
use crate::run::Actor;
use crate::sha;
use std::cmp::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Verified claims extracted from an RS256 JWT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedJwt {
    /// Subject (`sub`), e.g. Clerk user id (`user_...`).
    pub sub: String,
    /// Active organization id (`org_id`, or Clerk v2 compact `o.id`).
    pub org_id: Option<String>,
    /// Active organization role (`org_role`, or Clerk v2 compact `o.rol`).
    pub org_role: Option<String>,
    /// User e-mail address if present in the token claims (`email`).
    pub email: Option<String>,
    /// Authorized party (`azp`), e.g. the origin that requested the session token.
    pub azp: Option<String>,
    /// Session status claim (`sts`, e.g. `"active"` or `"pending"` in Clerk tokens).
    pub sts: Option<String>,
    /// Token version claim (`v`, e.g. `2` in Clerk v2 session tokens).
    pub version: Option<i64>,
    /// Expiration time (`exp`, Unix seconds).
    pub exp: i64,
    /// The verified payload JSON object as UTF-8 text.
    pub claims_json: String,
}

/// ASN.1 DER DigestInfo prefix for SHA-256 (RFC 8017 §9.2):
/// `SEQUENCE { SEQUENCE { OID sha256, NULL }, OCTET STRING (32 bytes) }`.
const SHA256_DIGEST_INFO: [u8; 19] = [0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20];

/// Maximum decoded size accepted for any single base64url segment (64 KiB).
const MAX_B64_BYTES: usize = 64 * 1024;

/// Verify an RS256 or ES256 JWT against a JWKS JSON document (`{"keys":[...]}`).
///
/// Checks:
/// - JWT structure (3 base64url parts) and header `alg` in `{"RS256", "ES256"}`.
/// - Matching RSA or EC P-256 signing key in `jwks_json` (by `kid` when present in the token header).
/// - Cryptographic signature over `header.payload` (RSASSA-PKCS1-v1_5 SHA-256 or ECDSA P-256 SHA-256).
/// - Required `sub`, `iss` (exact match with `issuer`), and `exp` (`now_sec < exp`).
/// - Optional `nbf` (`now_sec >= nbf`) and optional `audience` (`aud` string or string array).
pub fn verify_jwt_with_leeway(
    token: &str,
    jwks_json: &str,
    issuer: &str,
    audience: Option<&str>,
    now_ms: i64,
    leeway_secs: i64,
) -> Result<VerifiedJwt, String> {
    if issuer.is_empty() {
        return Err("issuer must not be empty".to_string());
    }
    let leeway = leeway_secs.clamp(0, 300);
    let mut parts = token.split('.');
    let (h_b64, p_b64, s_b64) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(p), Some(s), None) if !h.is_empty() && !p.is_empty() && !s.is_empty() => (h, p, s),
        _ => return Err("malformed JWT: expected three dot-separated segments".to_string()),
    };

    let header_bytes = base64url_decode(h_b64).ok_or_else(|| "invalid base64url in JWT header".to_string())?;
    let header_str = std::str::from_utf8(&header_bytes).map_err(|_| "JWT header is not UTF-8".to_string())?;
    let header = json::parse(header_str).map_err(|e| format!("JWT header is not valid JSON: {e}"))?;
    let alg = header.get("alg").and_then(Json::as_str).unwrap_or("");
    if !matches!(alg, "RS256" | "ES256") {
        return Err("unsupported JWT algorithm: only RS256 and ES256 are accepted".to_string());
    }
    // RFC 7515, 4.1.11: a token that names extensions its reader has to understand is refused
    // by one that does not. This one understands none.
    if header.get("crit").is_some() {
        return Err("unsupported JWT: its header has `crit`".to_string());
    }
    let kid = header.get("kid").and_then(Json::as_str);

    let payload_bytes = base64url_decode(p_b64).ok_or_else(|| "invalid base64url in JWT payload".to_string())?;
    let claims_json = String::from_utf8(payload_bytes).map_err(|_| "JWT payload is not UTF-8".to_string())?;
    let claims = json::parse(&claims_json).map_err(|e| format!("JWT payload is not valid JSON: {e}"))?;
    if !matches!(claims, Json::Obj(_)) {
        return Err("JWT payload must be a JSON object".to_string());
    }

    let sig_bytes = base64url_decode(s_b64).ok_or_else(|| "invalid base64url in JWT signature".to_string())?;
    let signing_input = format!("{h_b64}.{p_b64}");

    match alg {
        "RS256" => {
            let (n_bytes, e_bytes) = find_rsa_key(jwks_json, kid)?;
            verify_rs256_signature(signing_input.as_bytes(), &sig_bytes, &n_bytes, &e_bytes)?;
        }
        "ES256" => {
            let (x, y) = find_ec_p256_key(jwks_json, kid)?;
            verify_es256_signature(signing_input.as_bytes(), &sig_bytes, &x, &y)?;
        }
        _ => unreachable!(),
    }

    // Validate standard claims after cryptographic verification.
    let now_sec = now_ms.div_euclid(1000);
    let exp = claims.get("exp").and_then(Json::as_int).ok_or_else(|| "JWT is missing integer `exp` claim".to_string())?;
    if now_sec >= exp.saturating_add(leeway) {
        return Err("JWT has expired".to_string());
    }
    if let Some(nbf) = claims.get("nbf") {
        let nbf_sec = nbf.as_int().ok_or_else(|| "JWT `nbf` claim must be an integer".to_string())?;
        if now_sec.saturating_add(leeway) < nbf_sec {
            return Err("JWT is not yet valid (`nbf` is in the future)".to_string());
        }
    }
    let iss = claims.get("iss").and_then(Json::as_str).ok_or_else(|| "JWT is missing `iss` claim".to_string())?;
    if iss != issuer {
        return Err("JWT `iss` claim does not match expected issuer".to_string());
    }
    if let Some(want_aud) = audience {
        let aud_ok = match claims.get("aud") {
            Some(Json::Str(s)) => s == want_aud,
            Some(Json::Arr(items)) => items.iter().any(|item| item.as_str() == Some(want_aud)),
            _ => false,
        };
        if !aud_ok {
            return Err("JWT `aud` claim does not match expected audience".to_string());
        }
    }
    let sub = claims.get("sub").and_then(Json::as_str).filter(|s| !s.is_empty()).ok_or_else(|| "JWT is missing `sub` claim".to_string())?.to_string();

    // Support both Clerk session token v1 (`org_id`, `org_role`) and v2 compact (`o.id`, `o.rol`).
    let org_id = claims
        .get("org_id")
        .and_then(Json::as_str)
        .or_else(|| claims.get("o").and_then(|o| o.get("id")).and_then(Json::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let org_role = claims
        .get("org_role")
        .and_then(Json::as_str)
        .or_else(|| claims.get("o").and_then(|o| o.get("rol")).and_then(Json::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let email = claims.get("email").and_then(Json::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let azp = claims.get("azp").and_then(Json::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let sts = claims.get("sts").and_then(Json::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let version = claims.get("v").and_then(Json::as_int);

    Ok(VerifiedJwt { sub, org_id, org_role, email, azp, sts, version, exp, claims_json })
}

/// Verify an RS256 or ES256 JWT against a JWKS JSON document (`{"keys":[...]}`).
pub fn verify_jwt(token: &str, jwks_json: &str, issuer: &str, audience: Option<&str>, now_ms: i64) -> Result<VerifiedJwt, String> {
    verify_jwt_with_leeway(token, jwks_json, issuer, audience, now_ms, 0)
}

/// Verify an RS256 (or ES256) JWT against a JWKS JSON document (`{"keys":[...]}`).
pub fn verify_rs256_jwt(token: &str, jwks_json: &str, issuer: &str, audience: Option<&str>, now_ms: i64) -> Result<VerifiedJwt, String> {
    verify_jwt_with_leeway(token, jwks_json, issuer, audience, now_ms, 0)
}

/// Like [`verify_rs256_jwt`], allowing up to `leeway_secs` (clamped to `0..=300`) of clock skew.
pub fn verify_rs256_jwt_with_leeway(
    token: &str,
    jwks_json: &str,
    issuer: &str,
    audience: Option<&str>,
    now_ms: i64,
    leeway_secs: i64,
) -> Result<VerifiedJwt, String> {
    verify_jwt_with_leeway(token, jwks_json, issuer, audience, now_ms, leeway_secs)
}

fn find_ec_p256_key(jwks_json: &str, kid: Option<&str>) -> Result<([u8; 32], [u8; 32]), String> {
    let jwks = json::parse(jwks_json).map_err(|e| format!("invalid JWKS JSON: {e}"))?;
    let Some(Json::Arr(keys)) = jwks.get("keys") else {
        return Err("JWKS JSON must contain a `keys` array".to_string());
    };
    let mut matches: Vec<&Json> = Vec::new();
    for key in keys {
        if key.get("kty").and_then(Json::as_str) != Some("EC") {
            continue;
        }
        if key.get("crv").and_then(Json::as_str) != Some("P-256") {
            continue;
        }
        if let Some(u) = key.get("use").and_then(Json::as_str)
            && u != "sig"
        {
            continue;
        }
        if let Some(alg) = key.get("alg").and_then(Json::as_str)
            && alg != "ES256"
        {
            continue;
        }
        if let Some(want_kid) = kid {
            if key.get("kid").and_then(Json::as_str) == Some(want_kid) {
                matches.push(key);
            }
        } else {
            matches.push(key);
        }
    }
    let key = match matches.as_slice() {
        [one] => *one,
        [] => return Err("no matching ES256 key found in JWKS".to_string()),
        _ => return Err("multiple ES256 keys match in JWKS; token must specify a unique `kid`".to_string()),
    };
    let decode_coord = |field: &str| -> Result<[u8; 32], String> {
        let b64 = key.get(field).and_then(Json::as_str).ok_or_else(|| format!("EC JWK is missing `{field}` coordinate"))?;
        let raw = base64url_decode(b64).ok_or_else(|| format!("invalid base64url in EC JWK `{field}`"))?;
        if raw.is_empty() || raw.len() > 32 {
            return Err(format!("EC P-256 JWK `{field}` must be 1..=32 bytes"));
        }
        let mut out = [0u8; 32];
        out[32 - raw.len()..].copy_from_slice(&raw);
        Ok(out)
    };
    Ok((decode_coord("x")?, decode_coord("y")?))
}

fn push_der_int(out: &mut Vec<u8>, bytes: &[u8]) {
    let trimmed = trim_leading_zeros(bytes);
    out.push(0x02);
    if trimmed.is_empty() {
        out.push(1);
        out.push(0);
    } else if trimmed[0] & 0x80 != 0 {
        out.push((trimmed.len() + 1) as u8);
        out.push(0x00);
        out.extend_from_slice(trimmed);
    } else {
        out.push(trimmed.len() as u8);
        out.extend_from_slice(trimmed);
    }
}

fn ecdsa_raw_to_der(r: &[u8], s: &[u8]) -> Vec<u8> {
    let mut seq = Vec::with_capacity(72);
    push_der_int(&mut seq, r);
    push_der_int(&mut seq, s);
    let mut der = Vec::with_capacity(seq.len() + 2);
    der.push(0x30);
    der.push(seq.len() as u8);
    der.extend_from_slice(&seq);
    der
}

fn es256_verifier() -> Option<&'static dyn rustls::pki_types::SignatureVerificationAlgorithm> {
    static ALG: OnceLock<Option<&'static dyn rustls::pki_types::SignatureVerificationAlgorithm>> = OnceLock::new();
    *ALG.get_or_init(|| {
        #[allow(deprecated)] // Uses `ring` (no CMake/aws-lc-rs dependency), matching `crate::tls`.
        let provider = rustls::crypto::ring::default_provider();
        provider
            .signature_verification_algorithms
            .mapping
            .iter()
            .find(|(s, _)| *s == rustls::SignatureScheme::ECDSA_NISTP256_SHA256)
            .and_then(|(_, algs)| algs.first().copied())
    })
}

fn verify_es256_signature(message: &[u8], sig: &[u8], x: &[u8; 32], y: &[u8; 32]) -> Result<(), String> {
    if sig.len() != 64 {
        return Err("ES256 JWT signature must be 64 bytes (r || s)".to_string());
    }
    let mut pub_key = [0u8; 65];
    pub_key[0] = 0x04;
    pub_key[1..33].copy_from_slice(x);
    pub_key[33..65].copy_from_slice(y);
    let der_sig = ecdsa_raw_to_der(&sig[..32], &sig[32..64]);
    let alg = es256_verifier().ok_or_else(|| "ES256 verification algorithm unavailable".to_string())?;
    alg.verify_signature(&pub_key, message, &der_sig).map_err(|_| "JWT ES256 signature verification failed".to_string())
}

fn find_rsa_key(jwks_json: &str, kid: Option<&str>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let jwks = json::parse(jwks_json).map_err(|e| format!("invalid JWKS JSON: {e}"))?;
    let Some(Json::Arr(keys)) = jwks.get("keys") else {
        return Err("JWKS JSON must contain a `keys` array".to_string());
    };
    let mut matches: Vec<&Json> = Vec::new();
    for key in keys {
        if key.get("kty").and_then(Json::as_str) != Some("RSA") {
            continue;
        }
        if let Some(u) = key.get("use").and_then(Json::as_str)
            && u != "sig"
        {
            continue;
        }
        if let Some(alg) = key.get("alg").and_then(Json::as_str)
            && alg != "RS256"
        {
            continue;
        }
        if let Some(want_kid) = kid {
            if key.get("kid").and_then(Json::as_str) == Some(want_kid) {
                matches.push(key);
            }
        } else {
            matches.push(key);
        }
    }
    let key = match matches.as_slice() {
        [one] => *one,
        [] => return Err("no matching RS256 key found in JWKS".to_string()),
        _ => return Err("multiple RS256 keys match in JWKS; token must specify a unique `kid`".to_string()),
    };
    let n_b64 = key.get("n").and_then(Json::as_str).ok_or_else(|| "JWK is missing `n` modulus".to_string())?;
    let e_b64 = key.get("e").and_then(Json::as_str).ok_or_else(|| "JWK is missing `e` exponent".to_string())?;
    let n_raw = base64url_decode(n_b64).ok_or_else(|| "invalid base64url in JWK `n`".to_string())?;
    let e_raw = base64url_decode(e_b64).ok_or_else(|| "invalid base64url in JWK `e`".to_string())?;
    let n = trim_leading_zeros(&n_raw);
    let e = trim_leading_zeros(&e_raw);
    if n.len() < 128 || n.len() > 1024 {
        return Err("RSA modulus size must be between 1024 and 8192 bits".to_string());
    }
    if n[n.len() - 1] & 1 == 0 {
        return Err("RSA modulus must be odd".to_string());
    }
    if e.is_empty() || e.len() > 8 || (e.len() == 1 && e[0] < 3) || e[e.len() - 1] & 1 == 0 {
        return Err("RSA public exponent must be an odd integer >= 3".to_string());
    }
    Ok((n.to_vec(), e.to_vec()))
}

fn verify_rs256_signature(message: &[u8], sig: &[u8], n_bytes: &[u8], e_bytes: &[u8]) -> Result<(), String> {
    let k_bytes = n_bytes.len();
    // RFC 8017 §8.2.2: signature length must equal modulus length k.
    if sig.len() != k_bytes {
        return Err("JWT signature length does not match RSA key size".to_string());
    }
    let n = bytes_to_limbs(n_bytes);
    let s = bytes_to_limbs_padded(sig, n.len());
    // RFC 8017 §5.2.2: signature representative must satisfy 0 <= s < n.
    if cmp_limbs(&s, &n) != Ordering::Less {
        return Err("JWT signature is out of range for RSA modulus".to_string());
    }

    let em_limbs = mod_pow(&s, e_bytes, &n);
    let actual_em = limbs_to_bytes(&em_limbs, k_bytes);

    // Construct the exact expected PKCS#1 v1.5 EMSA-PKCS1-v1_5 block:
    // 0x00 || 0x01 || 0xff...0xff (len >= 8) || 0x00 || DigestInfo(SHA-256) || SHA256(message)
    let digest = sha::sha256(message);
    let t_len = SHA256_DIGEST_INFO.len() + digest.len(); // 51 bytes
    if k_bytes < t_len + 11 {
        return Err("RSA modulus too short for PKCS#1 v1.5 SHA-256".to_string());
    }
    let mut expected_em = vec![0xffu8; k_bytes];
    expected_em[0] = 0x00;
    expected_em[1] = 0x01;
    let sep = k_bytes - t_len - 1;
    expected_em[sep] = 0x00;
    expected_em[sep + 1..sep + 1 + SHA256_DIGEST_INFO.len()].copy_from_slice(&SHA256_DIGEST_INFO);
    expected_em[k_bytes - digest.len()..].copy_from_slice(&digest);

    if sha::same(&actual_em, &expected_em) { Ok(()) } else { Err("JWT signature verification failed".to_string()) }
}

fn trim_leading_zeros(b: &[u8]) -> &[u8] {
    let first = b.iter().position(|&x| x != 0).unwrap_or(b.len());
    &b[first..]
}

fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let t = text.trim_end_matches('=');
    if t.is_empty() || text.len() - t.len() > 2 || t.len() % 4 == 1 {
        return None;
    }
    let max_out = t.len() * 3 / 4;
    if max_out > MAX_B64_BYTES {
        return None;
    }
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(max_out);
    for chunk in t.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        // Reject non-canonical trailing bits (prevents base64url signature malleability).
        let trailing_mask = match chunk.len() {
            2 => 0x00ff_ffffu32 >> 8, // low 16 bits (only top 8 bits used)
            3 => 0x0000_00ffu32,      // low 8 bits (only top 16 bits used)
            _ => 0,
        };
        if (n & trailing_mask) != 0 {
            return None;
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..chunk.len() - 1]);
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------
// Big-integer Montgomery modular exponentiation over little-endian `u32` limbs.
// ---------------------------------------------------------------------------------------

fn bytes_to_limbs(bytes: &[u8]) -> Vec<u32> {
    let k = bytes.len().div_ceil(4);
    bytes_to_limbs_padded(bytes, k)
}

fn bytes_to_limbs_padded(bytes: &[u8], k: usize) -> Vec<u32> {
    let mut limbs = vec![0u32; k];
    for (i, &b) in bytes.iter().rev().enumerate() {
        let limb_idx = i / 4;
        let shift = (i % 4) * 8;
        if limb_idx < k {
            limbs[limb_idx] |= u32::from(b) << shift;
        }
    }
    limbs
}

fn limbs_to_bytes(limbs: &[u32], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for i in 0..len {
        let limb_idx = i / 4;
        let shift = (i % 4) * 8;
        let byte = limbs.get(limb_idx).map_or(0, |&w| (w >> shift) as u8);
        out[len - 1 - i] = byte;
    }
    out
}

fn cmp_limbs(a: &[u32], b: &[u32]) -> Ordering {
    for i in (0..a.len()).rev() {
        match a[i].cmp(&b[i]) {
            Ordering::Equal => {}
            ord => return ord,
        }
    }
    Ordering::Equal
}

fn sub_assign(a: &mut [u32], b: &[u32]) {
    let mut borrow = 0u64;
    for (x, &y) in a.iter_mut().zip(b.iter()) {
        let diff = u64::from(*x).wrapping_sub(u64::from(y)).wrapping_sub(borrow);
        *x = diff as u32;
        borrow = (diff >> 63) & 1;
    }
}

fn shl1(a: &mut [u32]) -> u32 {
    let mut carry = 0u32;
    for x in a.iter_mut() {
        let next = *x >> 31;
        *x = (*x << 1) | carry;
        carry = next;
    }
    carry
}

/// `-n0^{-1} mod 2^32` for odd `n0`.
fn mont_inv32(n0: u32) -> u32 {
    let mut inv: u32 = 1;
    for _ in 0..5 {
        inv = inv.wrapping_mul(2u32.wrapping_sub(n0.wrapping_mul(inv)));
    }
    inv.wrapping_neg()
}

/// `R^2 mod n` where `R = 2^(32 * n.len())`, computed via shift-and-subtract without division.
fn mont_r2(n: &[u32]) -> Vec<u32> {
    let k = n.len();
    let mut r = vec![0u32; k];
    r[0] = 1;
    for _ in 0..(64 * k) {
        let carry = shl1(&mut r);
        if carry != 0 || cmp_limbs(&r, n) != Ordering::Less {
            sub_assign(&mut r, n);
        }
    }
    r
}

/// Montgomery multiplication: `a * b * R^{-1} mod n` (requires `a < n`, `b < n`, `n` odd).
fn mont_mul(a: &[u32], b: &[u32], n: &[u32], n0_inv: u32) -> Vec<u32> {
    let k = n.len();
    let mut t = vec![0u32; k + 2];
    for &ai_u32 in a.iter().take(k) {
        let ai = u64::from(ai_u32);
        let mut carry = 0u64;
        for j in 0..k {
            let sum = u64::from(t[j]) + ai * u64::from(b[j]) + carry;
            t[j] = sum as u32;
            carry = sum >> 32;
        }
        let sum = u64::from(t[k]) + carry;
        t[k] = sum as u32;
        t[k + 1] = (u64::from(t[k + 1]) + (sum >> 32)) as u32;

        let m = u64::from(t[0].wrapping_mul(n0_inv));
        let mut carry = (u64::from(t[0]) + m * u64::from(n[0])) >> 32;
        for j in 1..k {
            let sum = u64::from(t[j]) + m * u64::from(n[j]) + carry;
            t[j - 1] = sum as u32;
            carry = sum >> 32;
        }
        let sum = u64::from(t[k]) + carry;
        t[k - 1] = sum as u32;
        t[k] = (u64::from(t[k + 1]) + (sum >> 32)) as u32;
        t[k + 1] = 0;
    }
    if t[k] != 0 || cmp_limbs(&t[..k], n) != Ordering::Less {
        sub_assign(&mut t[..k], n);
    }
    t.truncate(k);
    t
}

/// `base^exp mod n` using Montgomery multiplication.
fn mod_pow(base: &[u32], exp_bytes: &[u8], n: &[u32]) -> Vec<u32> {
    let k = n.len();
    let n0_inv = mont_inv32(n[0]);
    let r2 = mont_r2(n);
    let mut one = vec![0u32; k];
    one[0] = 1;
    let base_m = mont_mul(base, &r2, n, n0_inv);
    let mut res_m = mont_mul(&one, &r2, n, n0_inv);
    for &byte in exp_bytes {
        for bit in (0..8).rev() {
            res_m = mont_mul(&res_m, &res_m, n, n0_inv);
            if (byte >> bit) & 1 == 1 {
                res_m = mont_mul(&res_m, &base_m, n, n0_inv);
            }
        }
    }
    mont_mul(&res_m, &one, n, n0_inv)
}

// ---------------------------------------------------------------------------------------
// Declarative `[jwt]` Bearer-JWT / JWKS authentication for `kumi.toml`.
// ---------------------------------------------------------------------------------------

/// Static configuration handed over by generated `main` when `kumi.toml` declares `[jwt]`.
#[derive(Debug, Clone, Copy)]
pub struct JwtDecl {
    pub jwks_url: Option<&'static str>,
    pub jwks_url_env: Option<&'static str>,
    pub issuer: Option<&'static str>,
    pub issuer_env: Option<&'static str>,
    pub audience: Option<&'static str>,
    pub audience_env: Option<&'static str>,
    pub role: &'static str,
    pub role_claim: Option<&'static str>,
    pub query: Option<&'static str>,
    pub resource_metadata: Option<&'static str>,
    pub optional: bool,
}

struct JwtState {
    decl: JwtDecl,
    resolved: OnceLock<ResolvedJwt>,
    jwks: Jwks,
}

struct ResolvedJwt {
    jwks_url: String,
    issuer: String,
    audience: Option<String>,
}

static JWT_LIST: OnceLock<Vec<JwtState>> = OnceLock::new();

const JWKS_TTL: Duration = Duration::from_secs(600);
const JWKS_REFRESH_MIN: Duration = Duration::from_secs(30);
const JWKS_TIMEOUT: Duration = Duration::from_secs(5);
/// After a fetch that failed, how long before the next.
const JWKS_PAUSE: Duration = Duration::from_secs(2);
const JWKS_MAX_BYTES: u64 = 256 * 1024;
const JWT_MAX_LEN: usize = 8192;
const JWT_DEFAULT_LEEWAY_SECS: i64 = 30;

/// Called by generated `main` before the server starts when `kumi.toml` declares `[jwt]`.
pub fn declare(decl: JwtDecl) {
    declare_all(Box::leak(vec![decl].into_boxed_slice()));
}

/// Called by generated `main` before the server starts when `kumi.toml` declares `[jwt]` or `[[jwt]]`.
pub fn declare_all(decls: &'static [JwtDecl]) {
    if decls.is_empty() {
        return;
    }
    let list = decls.iter().copied().map(|decl| JwtState { decl, resolved: OnceLock::new(), jwks: Jwks::default() }).collect();
    let _ = JWT_LIST.set(list);
}

/// True when `kumi.toml` declares `[jwt]` or `[[jwt]]`.
pub fn declared() -> bool {
    JWT_LIST.get().is_some_and(|l| !l.is_empty())
}

/// Resolve and validate all `[jwt]` / `[[jwt]]` runtime settings (env vars and URLs) at server startup.
pub fn init_from_env() -> Result<(), String> {
    let Some(list) = JWT_LIST.get() else { return Ok(()) };
    for state in list {
        let resolve_opt = |lit: Option<&str>, env_name: Option<&str>, field: &str| -> Result<Option<String>, String> {
            if let Some(s) = lit {
                return Ok(Some(s.to_string()));
            }
            if let Some(var) = env_name {
                let val = std::env::var(var).unwrap_or_default();
                let trimmed = val.trim();
                if trimmed.is_empty() {
                    if state.decl.optional {
                        return Ok(None);
                    }
                    return Err(format!("[jwt]: environment variable `{var}` ({field}) is not set"));
                }
                return Ok(Some(trimmed.to_string()));
            }
            Ok(None)
        };
        let jwks_url = match resolve_opt(state.decl.jwks_url, state.decl.jwks_url_env, "jwks_url_env")? {
            Some(url) => url,
            None if state.decl.optional => {
                crate::log::info("jwt", "[jwt]: optional and jwks_url_env is not set; JWT provider disabled");
                continue;
            }
            None => return Err("[jwt]: missing jwks_url".to_string()),
        };
        let issuer = match resolve_opt(state.decl.issuer, state.decl.issuer_env, "issuer_env")? {
            Some(iss) => iss,
            None if state.decl.optional => {
                crate::log::info("jwt", "[jwt]: optional and issuer_env is not set; JWT provider disabled");
                continue;
            }
            None => return Err("[jwt]: missing issuer".to_string()),
        };
        crate::outbound::host_of(&jwks_url)
            .map_err(|_| format!("[jwt]: invalid jwks_url `{jwks_url}` (must be https://, or http://localhost / http://127.0.0.1 for local dev)"))?;
        let audience = resolve_opt(state.decl.audience, state.decl.audience_env, "audience_env")?;
        let _ = state.resolved.set(ResolvedJwt { jwks_url, issuer, audience });
    }
    Ok(())
}

/// True when `token` looks like a compact JWT (`eyJ...` header with three dot-separated segments).
pub fn looks_like_jwt(token: &str) -> bool {
    token.len() <= JWT_MAX_LEN
        && token.starts_with("eyJ")
        && token.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'='))
        && token.split('.').count() == 3
}

/// Extract a raw `Authorization: Bearer <token>` value (allowing JWTs up to 8 KiB).
pub fn bearer_raw(req: &Req) -> Option<&str> {
    let value = req.header("authorization")?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() && token.len() <= JWT_MAX_LEN).then_some(token)
}

fn fetch_jwks(url: &str) -> Result<String, String> {
    let ans = crate::outbound::get_raw(url, JWKS_TIMEOUT, JWKS_MAX_BYTES)?;
    if ans.status != 200 {
        return Err(format!("JWKS endpoint answered HTTP {}", ans.status));
    }
    let parsed = json::parse(&ans.body).map_err(|e| format!("JWKS response is not valid JSON: {e}"))?;
    let Some(Json::Arr(keys)) = parsed.get("keys") else {
        return Err("JWKS response has no `keys` array".to_string());
    };
    if keys.len() > 64 {
        return Err("JWKS response has more than 64 keys".to_string());
    }
    Ok(ans.body)
}

/// The provider's keys, and what is known of the last attempt to fetch them.
#[derive(Default)]
struct JwksCache {
    /// The keys, and when they came.
    keys: Option<(Arc<str>, Instant)>,
    /// When the last attempt ended, and why it failed if it did.
    asked: Option<(Instant, Option<String>)>,
    /// A thread is fetching now.
    fetching: bool,
}

#[derive(Default)]
struct Jwks {
    cache: Mutex<JwksCache>,
    fetched: Condvar,
}

/// Ends an attempt, also one that panicked: the threads that wait for it go on.
struct Attempt<'a> {
    jwks: &'a Jwks,
    got: Result<Arc<str>, String>,
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        let mut cache = self.jwks.lock();
        let now = Instant::now();
        cache.fetching = false;
        let failed = match std::mem::replace(&mut self.got, Err(String::new())) {
            Ok(keys) => {
                cache.keys = Some((keys, now));
                None
            }
            Err(why) => Some(why),
        };
        cache.asked = Some((now, failed));
        self.jwks.fetched.notify_all();
    }
}

impl Jwks {
    fn lock(&self) -> MutexGuard<'_, JwksCache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The keys to check a token with, not older than `JWKS_TTL`. `lacking`: keys that were
    /// just found not to hold the token's, so newer ones are wanted.
    ///
    /// One thread at a time fetches. The others wait for it while the provider answers; once an
    /// attempt has failed they are told so at once, and the next attempt waits `JWKS_PAUSE`.
    /// Otherwise a provider that is down would hold every thread that is sent a token, signed or
    /// made up, for as long as a fetch may take.
    fn get(&self, lacking: Option<&Arc<str>>, fetch: &dyn Fn() -> Result<String, String>) -> Result<Arc<str>, String> {
        let mut cache = self.lock();
        let mut waited = false;
        loop {
            if let Some((keys, came)) = &cache.keys
                && came.elapsed() < JWKS_TTL
                && lacking.is_none_or(|old| !Arc::ptr_eq(old, keys))
            {
                return Ok(keys.clone());
            }
            if let Some((when, failed)) = &cache.asked {
                let pause = if lacking.is_some() { JWKS_REFRESH_MIN } else { JWKS_PAUSE };
                match failed {
                    Some(why) if waited || cache.fetching || when.elapsed() < pause => return Err(why.clone()),
                    None if lacking.is_some() && when.elapsed() < pause => return Err(NO_NEWER_KEYS.to_string()),
                    _ => {}
                }
            }
            if !cache.fetching {
                break;
            }
            cache = self.fetched.wait(cache).unwrap_or_else(|e| e.into_inner());
            waited = true;
        }
        cache.fetching = true;
        drop(cache);
        let mut attempt = Attempt { jwks: self, got: Err("the fetch of the JWKS panicked".to_string()) };
        attempt.got = fetch().map(Arc::from);
        attempt.got.clone()
    }
}

const NO_NEWER_KEYS: &str = "the JWKS was fetched a moment ago and has no such key";

fn verify_with_cached_jwks(state: &JwtState, resolved: &ResolvedJwt, token: &str, now_ms: i64) -> Result<VerifiedJwt, String> {
    let fetch = || fetch_jwks(&resolved.jwks_url);
    let verify = |keys: &str| verify_jwt_with_leeway(token, keys, &resolved.issuer, resolved.audience.as_deref(), now_ms, JWT_DEFAULT_LEEWAY_SECS);
    let keys = state.jwks.get(None, &fetch)?;
    match verify(&keys) {
        // The provider changed its keys, or someone made up a key's name: asked at most once per
        // `JWKS_REFRESH_MIN`, whether that works or not.
        Err(e) if e.contains("no matching RS256 key") || e.contains("no matching ES256 key") => match state.jwks.get(Some(&keys), &fetch) {
            Ok(newer) => verify(&newer),
            Err(_) => Err(e),
        },
        other => other,
    }
}

/// Peek unverified `iss` claim strictly to route a token to its matching `[[jwt]]` provider
/// (cryptographic verification still enforces the exact `iss` afterwards).
fn peek_unverified_iss(token: &str) -> Option<String> {
    let mut parts = token.split('.');
    let _h = parts.next()?;
    let p_b64 = parts.next()?;
    let payload_bytes = base64url_decode(p_b64)?;
    let claims_str = std::str::from_utf8(&payload_bytes).ok()?;
    let claims = json::parse(claims_str).ok()?;
    claims.get("iss").and_then(Json::as_str).map(str::to_string)
}

/// Authenticate a Bearer JWT against any configured `[jwt]` / `[[jwt]]` provider and map it
/// to an [`Actor`], optionally running the provider's `query` (`SELECT id[, role] ... WHERE external_id = :sub`).
pub fn authenticate<F>(token: &str, now_ms: i64, run_query: F) -> Option<Actor>
where
    F: FnMut(&str, &str) -> Option<Vec<Vec<Val>>>,
{
    authenticate_inner(token, now_ms, false, run_query).map(|(actor, _)| actor)
}

/// Like [`authenticate`], also returning the verified token's expiration time (`exp * 1000`, ms).
pub fn authenticate_with_exp<F>(token: &str, now_ms: i64, run_query: F) -> Option<(Actor, i64)>
where
    F: FnMut(&str, &str) -> Option<Vec<Vec<Val>>>,
{
    authenticate_inner(token, now_ms, false, run_query)
}

/// Authenticate a Bearer JWT by cryptographically verifying its JWKS signature, `iss`, `aud`,
/// `exp`/`nbf`, and `sub` without running `[jwt].query`. Used by routes that declare
/// `jwt_skip_query = true` (such as lockout/deactivation/onboarding status routes).
pub fn authenticate_claims_only(token: &str, now_ms: i64) -> Option<Actor> {
    authenticate_inner(token, now_ms, true, |_, _| None).map(|(actor, _)| actor)
}

/// Like [`authenticate_claims_only`], also returning the verified token's expiration time (`exp * 1000`, ms).
pub fn authenticate_claims_only_with_exp(token: &str, now_ms: i64) -> Option<(Actor, i64)> {
    authenticate_inner(token, now_ms, true, |_, _| None)
}

fn authenticate_inner<F>(token: &str, now_ms: i64, skip_query: bool, mut run_query: F) -> Option<(Actor, i64)>
where
    F: FnMut(&str, &str) -> Option<Vec<Vec<Val>>>,
{
    let list = JWT_LIST.get()?;
    let token_iss = peek_unverified_iss(token);
    let mut last_err: Option<String> = None;
    for state in list {
        let Some(resolved) = state.resolved.get() else { continue };
        if list.len() > 1
            && let Some(ref iss) = token_iss
            && iss != &resolved.issuer
        {
            continue;
        }
        let verified = match verify_with_cached_jwks(state, resolved, token, now_ms) {
            Ok(v) => v,
            Err(why) => {
                last_err = Some(why);
                continue;
            }
        };
        if !crate::run::sub_ok(&verified.sub) {
            return None;
        }
        let exp_ms = verified.exp.saturating_mul(1000);
        let claim_role = state.decl.role_claim.and_then(|claim| {
            let obj = json::parse(&verified.claims_json).ok()?;
            obj.path(claim).and_then(Json::as_str).filter(|s| !s.is_empty() && s.len() <= 64).map(str::to_string)
        });
        let default_role = claim_role.as_deref().unwrap_or(state.decl.role);
        if !skip_query && let Some(sql) = state.decl.query {
            let rows = run_query(sql, &verified.sub)?;
            let row = rows.first()?;
            let role = match row.get(1) {
                Some(Val::Text(r)) if !r.is_empty() => r.as_str(),
                _ => default_role,
            };
            return match row.first()? {
                Val::Int(id) => Some((Actor::new(*id, role), exp_ms)),
                Val::Text(sub) if crate::run::sub_ok(sub) => Some((Actor::with_sub(sub, role), exp_ms)),
                _ => None,
            };
        }
        return Some((Actor::with_sub(&verified.sub, default_role), exp_ms));
    }
    if let Some(why) = last_err {
        crate::log::warn("jwt", &format!("bearer token rejected: {why}"));
    } else if list.iter().any(|s| s.resolved.get().is_some()) {
        crate::log::warn("jwt", "bearer token rejected: issuer did not match any configured [jwt] provider");
    }
    None
}

/// Compute `WWW-Authenticate: Bearer resource_metadata="..."` when `[jwt]` / `[[jwt]]` declares
/// `resource_metadata` (RFC 9728 Protected Resource Metadata).
pub fn www_authenticate_header(req: &Req, dev: bool) -> Option<String> {
    let path = JWT_LIST.get()?.iter().find_map(|s| s.decl.resource_metadata)?;
    let host = req.header("host")?.trim();
    if host.is_empty() || host.chars().any(|c| c.is_control() || matches!(c, '"' | '\\' | ' ' | '/')) {
        return None;
    }
    let proto = if dev && crate::outbound::loopback_host(host) { "http" } else { "https" };
    Some(format!("Bearer resource_metadata=\"{proto}://{host}{path}\""))
}

/// Attach `WWW-Authenticate` on `401` responses when `[jwt] resource_metadata` is configured
/// and the response does not already carry one.
pub fn apply_www_authenticate(resp: &mut Resp, req: &Req, dev: bool) {
    if resp.status != 401 || resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("www-authenticate")) {
        return;
    }
    if let Some(val) = www_authenticate_header(req, dev) {
        resp.headers.push(("www-authenticate".into(), val));
    }
}

/// Sign a compact RS256 JWT (`header.payload.signature`) using an RSA private key stored either as:
/// - a raw PEM string (`-----BEGIN PRIVATE KEY-----...` or `-----BEGIN RSA PRIVATE KEY-----...`,
///   including single-line `\n`-escaped env vars),
/// - a Base64-encoded PEM string (common in video/API dashboards such as signed playback keys), or
/// - a raw or Base64-encoded service-account JSON object containing `"private_key"` (and optional
///   `"client_email"` and `"private_key_id"`).
///
/// When given a service-account JSON object:
/// - if `claims_json` omits `"iss"` (or sets it to `""` or `"$client_email"`), `"iss"` is filled from `"client_email"`;
/// - if `"sub"` is `"$client_email"`, it is also replaced with `"client_email"`;
/// - if `kid` is `None`/empty and `"private_key_id"` is present, `"kid"` is set in the JWT header.
pub fn sign_rs256_jwt(key_or_sa_json: &str, kid: Option<&str>, claims_json: &str) -> Result<String, String> {
    use rustls::SignatureScheme;
    use rustls_pki_types::PrivateKeyDer;
    use rustls_pki_types::pem::PemObject;

    let mut claim_pairs = match json::parse(claims_json) {
        Ok(Json::Obj(pairs)) => pairs,
        Ok(_) => return Err("RS256 JWT claims must be a JSON object".to_string()),
        Err(e) => return Err(format!("RS256 JWT claims are not valid JSON: {e}")),
    };

    let mut trimmed = key_or_sa_json.trim().to_string();
    if !trimmed.starts_with('{')
        && !trimmed.contains("-----BEGIN ")
        && let Some(decoded) = crate::fmt::base64_decode(&trimmed)
        && let Ok(text) = String::from_utf8(decoded)
    {
        let inner = text.trim();
        if inner.starts_with('{') || inner.contains("-----BEGIN ") {
            trimmed = inner.to_string();
        }
    }
    let (pem_key, sa_email, sa_kid): (String, Option<String>, Option<String>) = if trimmed.starts_with('{') {
        let sa = json::parse(&trimmed).map_err(|_| "RS256 signing secret is not valid service-account JSON".to_string())?;
        let pk = sa
            .text("private_key")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "RS256 service-account JSON is missing a non-empty `private_key` field".to_string())?
            .to_string();
        let email = sa.text("client_email").filter(|s| !s.is_empty()).map(str::to_string);
        let pk_id = sa.text("private_key_id").filter(|s| !s.is_empty()).map(str::to_string);
        (pk, email, pk_id)
    } else {
        (trimmed, None, None)
    };

    let mut claims_modified = false;
    if let Some(email) = sa_email.as_deref() {
        match claim_pairs.iter_mut().find(|(k, _)| k == "iss") {
            Some((_, v)) if matches!(&*v, Json::Str(s) if s.is_empty() || s == "$client_email") => {
                *v = Json::Str(email.to_string());
                claims_modified = true;
            }
            None => {
                claim_pairs.push(("iss".to_string(), Json::Str(email.to_string())));
                claims_modified = true;
            }
            _ => {}
        }
        if let Some((_, v)) = claim_pairs.iter_mut().find(|(k, _)| k == "sub")
            && matches!(v, Json::Str(s) if s == "$client_email")
        {
            *v = Json::Str(email.to_string());
            claims_modified = true;
        }
    }
    let effective_claims = if claims_modified { Json::Obj(claim_pairs).to_string() } else { claims_json.to_string() };
    let effective_kid = kid.filter(|k| !k.is_empty()).or(sa_kid.as_deref());

    let mut normalized = if pem_key.contains("\\n") && !pem_key.contains('\n') { pem_key.replace("\\n", "\n") } else { pem_key };
    if !normalized.contains("-----BEGIN ")
        && let Some(decoded) = crate::fmt::base64_decode(&normalized)
        && let Ok(text) = String::from_utf8(decoded)
        && text.contains("-----BEGIN ")
    {
        normalized = if text.contains("\\n") && !text.contains('\n') { text.replace("\\n", "\n") } else { text };
    }
    let key_der = PrivateKeyDer::from_pem_slice(normalized.as_bytes()).map_err(|_| "RS256 signing key is not a valid PEM private key".to_string())?;
    let signing_key = rustls::crypto::ring::sign::any_supported_type(&key_der).map_err(|_| "RS256 signing key could not be loaded".to_string())?;
    let signer =
        signing_key.choose_scheme(&[SignatureScheme::RSA_PKCS1_SHA256]).ok_or_else(|| "RS256 signing key is not an RSA key supporting RS256".to_string())?;

    let mut header = String::from(r#"{"alg":"RS256","typ":"JWT""#);
    if let Some(k) = effective_kid
        && !k.is_empty()
    {
        header.push_str(r#","kid":"#);
        json::str_into(&mut header, k);
    }
    header.push('}');

    let b64url = |bytes: &[u8]| crate::files::base64_encode(bytes).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
    let signing_input = format!("{}.{}", b64url(header.as_bytes()), b64url(effective_claims.as_bytes()));
    let sig = signer.sign(signing_input.as_bytes()).map_err(|_| "RS256 signing failed".to_string())?;
    Ok(format!("{signing_input}.{}", b64url(&sig)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    // Real RSA-2048 public key (n, e=65537) and RS256 JWTs signed with OpenSSL (`openssl dgst -sha256 -sign`).
    const JWKS: &str = r#"{"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"test-key-1","n":"vFyworo8ggqb9cE-gRkdOS2RqExfJjd7mbGsUVruPfGW5fLEFD7l9lNzNFTLhCkQg8vVpZ1oHOppuzdZdaR1hQb0_l2iCm40dR6gVD6kMB3bNWtg1Q5-cnAZ0AYIoC0zLSkkwqqpRhojrL14-fNZHqLDeIAvoUxd45dCbtYvoDoPNmiyQ53SN18occxG8EOSajHQqMvIugvJLzh8icR9VMvIip3fQuMgJ8i3hNzxCw3F9kKwirOqpsaXOF7ngrwEKt1dnzPgScZ28OUEy0TZgWtafq0kwwM88qMsMIc1OUjbY749TMqI4N6APHyKE8SUmq2pHrHwSLRIxDdYjW6p4Q","e":"AQAB"}]}"#;
    const JWKS_WRONG_KEY: &str = r#"{"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"test-key-1","n":"oFWsgX-vuiPu15zTdXh95KL8hdk9lxQd5mYSZeSD1aMjbns5FcZEKqrmFojmNnl-m4xIXRnLCgVPieKZYEVxeKJNqAAYs2aRKNEvQUli1y1A0z3OEuKdMqKFoY6NZE-oHOfruOgbk5siViICORSPM8IazMFHvprO4kCcTTfQI6-zfNcmnJPR85i_SIeU_naPMM-8He_JOFCfTqFvqBjOdi07MeupPNHwnrmTipzrs-z_GGUKHMowCYllJQ0D-VUysYr-7R_ZlotlqI-MCcBqXou7QCETVqNBJvxHXo5ePmiAtwdmwe81uQWtT900EzerlEXvrBDmrVSGuqlUsaKFGw","e":"AQAB"}]}"#;
    const JWT_OK: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6InRlc3Qta2V5LTEifQ.eyJzdWIiOiJ1c2VyXzJhYmMiLCJpc3MiOiJodHRwczovL2NsZXJrLmV4YW1wbGUuY29tIiwiYXVkIjoibXktYXBwIiwiZXhwIjoxODAwMDAxMDAwLCJuYmYiOjE4MDAwMDAwMDAsImVtYWlsIjoiYWRhQGV4YW1wbGUuY29tIiwib3JnX2lkIjoib3JnXzl4eXoiLCJvcmdfcm9sZSI6Im9yZzphZG1pbiJ9.sQAT9DC6XArsgKgQ1hL7GBiz4K_vp1M0rLlyJTxfLNYlT-jy5NDZffmkY_GjipPfkwSXERwKjU2ZoxSZi7672_VONgE3q7yn7Ujd2lZZg5m1A571Th9lBt1lda6M4r7Jme4_G8YKDnlefVdl0L2FJKNwCgRxP0kDnOGRPsBv1JuT0tMpIkRU-2_ParqfgGbE0qwWbaGOuvexN9pbbbDqjkCc8oo2pdm87nwSvZaOqj_NrS5m-pYSWHK40FpGKmG9lrM-l3VcUcG0rkX1YyYRM-0XfBrFB9hlhSg2mqjpW7dZGEsM4sbb11v5cupSiNHXy32jk4A6XXS4Rm9NtFH3KA";
    const JWT_V2: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6InRlc3Qta2V5LTEifQ.eyJzdWIiOiJ1c2VyX3YyIiwiaXNzIjoiaHR0cHM6Ly9jbGVyay5leGFtcGxlLmNvbSIsImV4cCI6MTgwMDAwMTAwMCwibyI6eyJpZCI6Im9yZ192MiIsInJvbCI6Im1lbWJlciJ9fQ.PK2YK0SNzv6QFET0Akyl8SEZBRVe4aqCRPOE2intXtTvdM7MiarSWVMsSinKiGq9ecUWBbWoKYzCdBGcO02L3ENZ5ZvAVKcGVut30N43LUKUg8Xifd9Z2RqEtcmGEimeNKGlbkEHctGb3m2l3lR3LWMptg7woLWtbMrcQS6RetcmczYX3cCqRQXpDS6zzCoaQc45Xhd_pOYadS_Ebi6xqVRUeWHtHbMJBhEQBpkzHrvl-Y8QyjUbS3-aRXR33dL1t1TEP20TvVvghYuOlhWJbO9QdgqbkpLdnvSFlON7SAwjv-mZfcILvTYlDp9fpBArOK8IPzT4KqyVo1ZzJLPKew";
    const ISSUER: &str = "https://clerk.example.com";
    const NOW_VALID_MS: i64 = 1_800_000_500_000;

    #[test]
    fn verifies_valid_rsa2048_jwt_and_org_claims() {
        let verified = verify_rs256_jwt(JWT_OK, JWKS, ISSUER, Some("my-app"), NOW_VALID_MS).unwrap();
        assert_eq!(verified.sub, "user_2abc");
        assert_eq!(verified.org_id.as_deref(), Some("org_9xyz"));
        assert_eq!(verified.org_role.as_deref(), Some("org:admin"));
        assert_eq!(verified.email.as_deref(), Some("ada@example.com"));
        assert_eq!(verified.exp, 1_800_001_000);
        assert!(verified.claims_json.contains("\"sub\":\"user_2abc\""));

        // Clerk v2 compact `o.id` / `o.rol` claims.
        let v2 = verify_rs256_jwt(JWT_V2, JWKS, ISSUER, None, NOW_VALID_MS).unwrap();
        assert_eq!(v2.sub, "user_v2");
        assert_eq!(v2.org_id.as_deref(), Some("org_v2"));
        assert_eq!(v2.org_role.as_deref(), Some("member"));
        assert_eq!(v2.email, None);
    }

    #[test]
    fn rejects_tampered_payload_and_wrong_key() {
        let mut parts: Vec<&str> = JWT_OK.split('.').collect();
        // Flip one character in the payload.
        let mut payload = parts[1].as_bytes().to_vec();
        payload[10] = if payload[10] == b'a' { b'b' } else { b'a' };
        let tampered_payload = String::from_utf8(payload).unwrap();
        parts[1] = &tampered_payload;
        let tampered = parts.join(".");
        let err = verify_rs256_jwt(&tampered, JWKS, ISSUER, Some("my-app"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("signature") || err.contains("JSON") || err.contains("UTF-8"), "{err}");

        // Wrong RSA key with matching kid (JWT_V2's signature < JWKS_WRONG_KEY's modulus, exercising full mod_pow mismatch).
        let err = verify_rs256_jwt(JWT_V2, JWKS_WRONG_KEY, ISSUER, None, NOW_VALID_MS).unwrap_err();
        assert!(err.contains("signature verification failed"), "{err}");
        // Signature >= wrong modulus is rejected by range check too.
        let err = verify_rs256_jwt(JWT_OK, JWKS_WRONG_KEY, ISSUER, Some("my-app"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("signature"), "{err}");

        // Unknown kid.
        let other_kid = JWKS.replace("test-key-1", "other-key");
        let err = verify_rs256_jwt(JWT_OK, &other_kid, ISSUER, Some("my-app"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("no matching RS256 key"), "{err}");
    }

    #[test]
    fn rejects_expired_future_nbf_wrong_issuer_and_wrong_audience() {
        // Expired (`now_sec == exp`).
        let err = verify_rs256_jwt(JWT_OK, JWKS, ISSUER, Some("my-app"), 1_800_001_000_000).unwrap_err();
        assert!(err.contains("expired"), "{err}");

        // Future `nbf` (`now_sec < nbf`).
        let err = verify_rs256_jwt(JWT_OK, JWKS, ISSUER, Some("my-app"), 1_799_999_999_000).unwrap_err();
        assert!(err.contains("not yet valid"), "{err}");

        // Wrong issuer.
        let err = verify_rs256_jwt(JWT_OK, JWKS, "https://other.example.com", Some("my-app"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("iss"), "{err}");

        // Wrong audience.
        let err = verify_rs256_jwt(JWT_OK, JWKS, ISSUER, Some("wrong-app"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("aud"), "{err}");

        // Algorithm none / malformed token.
        let err = verify_rs256_jwt("not.a.valid.jwt", JWKS, ISSUER, None, NOW_VALID_MS).unwrap_err();
        assert!(err.contains("malformed"), "{err}");

        // Leeway accepts tokens within clock-skew window (`exp` = 1_800_001_000, `nbf` = 1_800_000_000).
        let ok_after_exp = verify_rs256_jwt_with_leeway(JWT_OK, JWKS, ISSUER, Some("my-app"), 1_800_001_004_000, 5).unwrap();
        assert_eq!(ok_after_exp.sub, "user_2abc");
        let err_past_leeway = verify_rs256_jwt_with_leeway(JWT_OK, JWKS, ISSUER, Some("my-app"), 1_800_001_006_000, 5).unwrap_err();
        assert!(err_past_leeway.contains("expired"), "{err_past_leeway}");

        let ok_before_nbf = verify_rs256_jwt_with_leeway(JWT_OK, JWKS, ISSUER, Some("my-app"), 1_799_999_996_000, 5).unwrap();
        assert_eq!(ok_before_nbf.sub, "user_2abc");
        let err_before_leeway = verify_rs256_jwt_with_leeway(JWT_OK, JWKS, ISSUER, Some("my-app"), 1_799_999_994_000, 5).unwrap_err();
        assert!(err_before_leeway.contains("not yet valid"), "{err_before_leeway}");

        // Optional Clerk fields default to None when absent in claims.
        assert_eq!(ok_after_exp.azp, None);
        assert_eq!(ok_after_exp.sts, None);
        assert_eq!(ok_after_exp.version, None);
    }

    #[test]
    fn looks_like_jwt_distinguishes_jwts_from_opaque_api_keys() {
        assert!(looks_like_jwt(JWT_OK));
        assert!(looks_like_jwt(JWT_V2));
        assert!(!looks_like_jwt("sk_live_abc1234567890"));
        assert!(!looks_like_jwt("not.a.jwt"));
        assert!(!looks_like_jwt("eyJabc.only_two"));
        assert!(!looks_like_jwt("eyJabc.def.ghi.jkl"));
    }

    #[test]
    fn sign_rs256_jwt_roundtrips_through_verify_rs256_jwt() {
        let dir = std::env::temp_dir().join(format!("kumi-rs256-sign-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let key_path = dir.join("sa.pem");
        let st = std::process::Command::new("openssl")
            .args(["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", key_path.to_str().unwrap()])
            .output();
        let Ok(out) = st else { return };
        if !out.status.success() {
            return;
        }
        let pem = std::fs::read_to_string(&key_path).unwrap();
        let mod_out = std::process::Command::new("openssl").args(["rsa", "-in", key_path.to_str().unwrap(), "-modulus", "-noout"]).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let hex = String::from_utf8(mod_out.stdout).unwrap();
        let hex = hex.trim().strip_prefix("Modulus=").unwrap();
        let mut n_bytes = Vec::with_capacity(hex.len() / 2);
        for i in (0..hex.len()).step_by(2) {
            n_bytes.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
        }
        let b64url = |b: &[u8]| crate::files::base64_encode(b).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
        let jwks = format!(r#"{{"keys":[{{"kty":"RSA","use":"sig","alg":"RS256","kid":"sa-1","n":"{}","e":"AQAB"}}]}}"#, b64url(&n_bytes));
        let claims = r#"{"iss":"sa@example.iam.gserviceaccount.com","sub":"sa@example.iam.gserviceaccount.com","aud":"https://oauth2.googleapis.com/token","iat":1800000000,"exp":1800003600}"#;

        // Also test single-line escaped `\n` PEM format common in env vars.
        let escaped_pem = pem.replace('\n', "\\n");
        let token = sign_rs256_jwt(&escaped_pem, Some("sa-1"), claims).unwrap();
        let verified =
            verify_rs256_jwt(&token, &jwks, "sa@example.iam.gserviceaccount.com", Some("https://oauth2.googleapis.com/token"), 1_800_000_500_000).unwrap();
        assert_eq!(verified.sub, "sa@example.iam.gserviceaccount.com");

        // Also test Base64-encoded PEM (with surrounding whitespace) as issued by signing-key dashboards.
        let b64_pem = format!("  {}  ", crate::files::base64_encode(pem.as_bytes()));
        let b64_token = sign_rs256_jwt(&b64_pem, Some("sa-1"), claims).unwrap();
        let b64_verified =
            verify_rs256_jwt(&b64_token, &jwks, "sa@example.iam.gserviceaccount.com", Some("https://oauth2.googleapis.com/token"), 1_800_000_500_000).unwrap();
        assert_eq!(b64_verified.sub, "sa@example.iam.gserviceaccount.com");

        // Also test full service-account JSON pasted as-is (and Base64-encoded): auto-fills `iss`, `$client_email` `sub`, and `kid`.
        let sa_json = Json::object(&[
            ("type", Json::str("service_account")),
            ("private_key_id", Json::str("sa-1")),
            ("private_key", Json::str(&pem)),
            ("client_email", Json::str("sa@example.iam.gserviceaccount.com")),
        ])
        .to_string();
        let sa_claims = r#"{"sub":"$client_email","scope":"https://www.googleapis.com/auth/webmasters.readonly","aud":"https://oauth2.googleapis.com/token","iat":1800000000,"exp":1800003600}"#;
        let sa_token = sign_rs256_jwt(&sa_json, None, sa_claims).unwrap();
        let sa_verified =
            verify_rs256_jwt(&sa_token, &jwks, "sa@example.iam.gserviceaccount.com", Some("https://oauth2.googleapis.com/token"), 1_800_000_500_000).unwrap();
        assert_eq!(sa_verified.sub, "sa@example.iam.gserviceaccount.com");
        assert!(sa_verified.claims_json.contains("webmasters.readonly"));
        let b64_sa_token = sign_rs256_jwt(&crate::files::base64_encode(sa_json.as_bytes()), None, sa_claims).unwrap();
        let b64_sa_verified =
            verify_rs256_jwt(&b64_sa_token, &jwks, "sa@example.iam.gserviceaccount.com", Some("https://oauth2.googleapis.com/token"), 1_800_000_500_000)
                .unwrap();
        assert_eq!(b64_sa_verified.sub, "sa@example.iam.gserviceaccount.com");
    }

    #[test]
    fn verifies_valid_es256_jwt_and_rejects_tampering() {
        const ES256_JWKS: &str = r#"{"keys":[{"kty":"EC","crv":"P-256","use":"sig","alg":"ES256","kid":"ec-k1","x":"AD-ZkztXgZOnNwFQylKP5A_2YM-WqWCMDYLt8a0Mf-Q","y":"hVteQaeyZ8CNHOax2cDGMKT3ZaE7drt5ydR4Ap6JzAc"}]}"#;
        const ES256_JWT: &str = "eyJhbGciOiJFUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImVjLWsxIn0.eyJzdWIiOiJ1c2VyX2VzMjU2IiwiaXNzIjoiaHR0cHM6Ly9hdXRoLmV4YW1wbGUub3JnIiwiYXVkIjoiYXBwLXdlYiIsImV4cCI6MTgwMDAwMTAwMCwibmJmIjoxODAwMDAwMDAwLCJvcmdfaWQiOiJvcmdfZXMiLCJyb2xlIjoiYWRtaW4ifQ.OuB9E7Nd2ymGEgNbZjgAaGlTU-kGyBUivlLdHF67hmemnDbn_vnhM7LDqG82Z9baFVx3gY0LnhR8YJPxIe7teg";
        const ES256_ISS: &str = "https://auth.example.org";

        let verified = verify_jwt(ES256_JWT, ES256_JWKS, ES256_ISS, Some("app-web"), NOW_VALID_MS).unwrap();
        assert_eq!(verified.sub, "user_es256");
        assert_eq!(verified.org_id.as_deref(), Some("org_es"));
        assert_eq!(peek_unverified_iss(ES256_JWT).as_deref(), Some(ES256_ISS));

        // Tampered signature byte must fail verification.
        let mut tampered = ES256_JWT.to_string();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        let err = verify_jwt(&tampered, ES256_JWKS, ES256_ISS, Some("app-web"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("signature"), "unexpected err: {err}");

        // Wrong issuer / audience must fail.
        assert!(verify_jwt(ES256_JWT, ES256_JWKS, "https://other.example.org", Some("app-web"), NOW_VALID_MS).is_err());
        assert!(verify_jwt(ES256_JWT, ES256_JWKS, ES256_ISS, Some("wrong-aud"), NOW_VALID_MS).is_err());

        // RSA-only JWKS must fail to match ES256 key.
        let err = verify_jwt(ES256_JWT, JWKS, ES256_ISS, Some("app-web"), NOW_VALID_MS).unwrap_err();
        assert!(err.contains("no matching ES256 key"), "unexpected err: {err}");
    }

    #[test]
    fn a_token_that_names_extensions_it_needs_is_refused() {
        use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
        let rng = ring::rand::SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, doc.as_ref(), &rng).unwrap();
        let b64 = |bytes: &[u8]| {
            const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut out = String::new();
            for three in bytes.chunks(3) {
                let n = three.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - three.len()));
                (0..=three.len()).for_each(|i| out.push(DIGITS[(n >> (18 - 6 * i)) as usize & 63] as char));
            }
            out
        };
        let point = pair.public_key().as_ref();
        let jwks = format!(r#"{{"keys":[{{"kty":"EC","crv":"P-256","alg":"ES256","kid":"k","x":"{}","y":"{}"}}]}}"#, b64(&point[1..33]), b64(&point[33..65]));
        let token = |header: &str| {
            let signed = format!("{}.{}", b64(header.as_bytes()), b64(format!(r#"{{"sub":"u","iss":"{ISSUER}","exp":1800001000}}"#).as_bytes()));
            let sig = pair.sign(&rng, signed.as_bytes()).unwrap();
            format!("{signed}.{}", b64(sig.as_ref()))
        };
        let check = |header: &str| verify_jwt_with_leeway(&token(header), &jwks, ISSUER, None, NOW_VALID_MS, 0);
        assert_eq!(check(r#"{"alg":"ES256","kid":"k"}"#).unwrap().sub, "u");
        for crit in [r#"["b64"]"#, "[]", "null"] {
            let err = check(&format!(r#"{{"alg":"ES256","kid":"k","crit":{crit}}}"#)).unwrap_err();
            assert!(err.contains("crit"), "{err}");
        }
    }

    fn ago(d: Duration) -> Instant {
        Instant::now().checked_sub(d).expect("this machine has been up for longer")
    }

    #[test]
    fn one_thread_fetches_the_keys_and_the_others_wait_for_it() {
        let (jwks, asked) = (Jwks::default(), AtomicUsize::new(0));
        let fetch = || {
            asked.fetch_add(1, Relaxed);
            std::thread::sleep(Duration::from_millis(50));
            Ok("keys".to_string())
        };
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    start.wait();
                    assert_eq!(&*jwks.get(None, &fetch).unwrap(), "keys");
                });
            }
        });
        assert_eq!(asked.load(Relaxed), 1);
    }

    #[test]
    fn a_provider_that_is_down_is_asked_now_and_then_and_nobody_waits_for_it() {
        let (jwks, asked) = (Jwks::default(), AtomicUsize::new(0));
        let down = || {
            asked.fetch_add(1, Relaxed);
            Err::<String, _>("down".to_string())
        };
        for _ in 0..5 {
            assert_eq!(jwks.get(None, &down).unwrap_err(), "down");
        }
        assert_eq!(asked.load(Relaxed), 1);
        // The pause is over and another thread is at it: no one else waits, or asks too.
        jwks.lock().asked = Some((ago(JWKS_PAUSE), Some("down".into())));
        jwks.lock().fetching = true;
        assert_eq!(jwks.get(None, &down).unwrap_err(), "down");
        assert_eq!(asked.load(Relaxed), 1);
        jwks.lock().fetching = false;
        assert_eq!(&*jwks.get(None, &|| Ok("keys".into())).unwrap(), "keys");
        // Keys that are too old are not used because the provider is down.
        let old = jwks.lock().keys.clone().unwrap().0;
        jwks.lock().keys = Some((old, ago(JWKS_TTL)));
        assert_eq!(jwks.get(None, &down).unwrap_err(), "down");
    }

    #[test]
    fn an_unknown_key_is_looked_up_once_in_a_while_also_when_that_fails() {
        let (jwks, asked) = (Jwks::default(), AtomicUsize::new(0));
        let first = jwks.get(None, &|| Ok("one".into())).unwrap();
        let answers = |answer: Result<&'static str, &'static str>| {
            let asked = &asked;
            move || {
                asked.fetch_add(1, Relaxed);
                answer.map(str::to_string).map_err(str::to_string)
            }
        };
        assert!(jwks.get(Some(&first), &answers(Ok("two"))).is_err());
        assert_eq!(asked.load(Relaxed), 0, "the keys came a moment ago");
        jwks.lock().asked = Some((ago(JWKS_REFRESH_MIN), None));
        assert!(jwks.get(Some(&first), &answers(Err("down"))).is_err());
        assert!(jwks.get(Some(&first), &answers(Ok("two"))).is_err());
        assert_eq!(asked.load(Relaxed), 1);
        // Whoever has a key the server knows is served all the while.
        assert_eq!(&*jwks.get(None, &answers(Err("down"))).unwrap(), "one");
        jwks.lock().asked = Some((ago(JWKS_REFRESH_MIN), Some("down".into())));
        let second = jwks.get(Some(&first), &answers(Ok("two"))).unwrap();
        assert_eq!((&*second, asked.load(Relaxed)), ("two", 2));
        // And who still held the old ones is given the new ones without a fetch.
        assert_eq!(&*jwks.get(Some(&first), &answers(Err("down"))).unwrap(), "two");
        assert_eq!(asked.load(Relaxed), 2);
    }

    #[test]
    fn a_fetch_that_panics_leaves_nobody_waiting() {
        let jwks = Jwks::default();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| jwks.get(None, &|| panic!("in the fetch"))));
        assert!(ran.is_err());
        assert!(!jwks.lock().fetching);
        assert!(jwks.get(None, &|| Ok("keys".into())).is_err(), "within the pause");
    }
}
