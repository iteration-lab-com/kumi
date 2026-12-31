//! Small helpers a body uses when it signs people in: one-time codes from an authenticator
//! app (RFC 6238 over HMAC-SHA-1, which those apps require), the hash a sign-in with an
//! outside account sends ahead (PKCE, RFC 7636), and the claims of an identity token that
//! came straight from its issuer. They are here because a body cannot write them: it has no
//! bytes of a hash to work with, and no decoder.

use crate::sha;
use crate::webhook::Payload;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// SHA-1, for HMAC-SHA-1 only: authenticator apps compute their codes with it. Not exported
/// to bodies, and not for anything that needs a hash without collisions.
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = k.map(|b| b ^ 0x36).to_vec();
    inner.extend_from_slice(msg);
    let mut outer = k.map(|b| b ^ 0x5c).to_vec();
    outer.extend_from_slice(&sha1(&inner));
    sha1(&outer)
}

fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let (mut bits, mut have, mut out) = (0u32, 0u32, Vec::new());
    for c in text.bytes().filter(|c| !matches!(c, b' ' | b'-' | b'=')) {
        let v = BASE32.iter().position(|b| *b == c.to_ascii_uppercase())? as u32;
        bits = (bits << 5) | v;
        have += 5;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The secret of an authenticator app, made from a random token: `totp_secret(&cx.rng.token())`.
/// It is the token's bytes in base32, the form such apps take (typed in, or in an
/// `otpauth://` address). Text that is not hex gives an empty secret.
pub fn totp_secret(token: &str) -> String {
    let Some(bytes) = crate::webhook::hex_decode(token) else { return String::new() };
    let (mut bits, mut have, mut out) = (0u32, 0u32, String::new());
    for b in bytes {
        bits = (bits << 8) | u32::from(b);
        have += 8;
        while have >= 5 {
            have -= 5;
            out.push(BASE32[((bits >> have) & 31) as usize] as char);
            bits &= (1 << have) - 1;
        }
    }
    if have > 0 {
        out.push(BASE32[((bits << (5 - have)) & 31) as usize] as char);
    }
    out
}

/// The six-digit code an authenticator app shows for this secret at this time (RFC 6238:
/// HMAC-SHA-1, steps of thirty seconds). A body compares it with what the user typed, for
/// `cx.now` and for the step before, since clocks differ. A secret that is not base32 gives
/// an empty code, which no input of six digits equals.
pub fn totp(secret: &str, now_ms: i64) -> String {
    let Some(key) = base32_decode(secret) else { return String::new() };
    let step = (now_ms.max(0) / 30_000) as u64;
    let mac = hmac_sha1(&key, &step.to_be_bytes());
    let at = (mac[19] & 15) as usize;
    let code = u32::from_be_bytes([mac[at] & 0x7f, mac[at + 1], mac[at + 2], mac[at + 3]]) % 1_000_000;
    format!("{code:06}")
}

fn base64url(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(BASE64URL[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let (mut bits, mut have, mut out) = (0u32, 0u32, Vec::new());
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = BASE64URL.iter().position(|b| *b == c)? as u32;
        bits = (bits << 6) | v;
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    Some(out)
}

/// SHA-256 of a text in base64url without padding: the `code_challenge` a sign-in with an
/// outside account sends ahead of its `code_verifier` (PKCE, method `S256`).
pub fn sha256_base64url(text: &str) -> String {
    base64url(&sha::sha256(text.as_bytes()))
}

/// The claims of an identity token (a JWT), read **without checking its signature**:
/// `.text("sub")`, `.text("email")`, `.flag("email_verified")`, `.int("exp")`. Only for a
/// token this server was handed by its issuer a moment ago, in the answer to a request it
/// made itself (`cx.http`, over TLS): then the connection is what vouches for it. Never for
/// a token that came from a browser or any other caller. Text that is no such token reads
/// as having no claims.
pub fn jwt_claims_unverified(token: &str) -> Payload {
    let mut parts = token.split('.');
    let middle = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(_), Some(middle), Some(_), None) => base64url_decode(middle),
        _ => None,
    };
    Payload::new(&middle.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_and_its_hmac_give_the_published_values() {
        assert_eq!(sha::hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha::hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha::hex(&sha1(&[b'a'; 200])).len(), 40);
        // RFC 2202, cases 1 and 2.
        assert_eq!(sha::hex(&hmac_sha1(&[0x0b; 20], b"Hi There")), "b617318655057264e28bc0b6fb378c8ef146be00");
        assert_eq!(sha::hex(&hmac_sha1(b"Jefe", b"what do ya want for nothing?")), "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79");
    }

    /// RFC 6238, appendix B: the secret `12345678901234567890`, the SHA-1 column, cut to six digits.
    #[test]
    fn the_codes_are_the_published_ones() {
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        for (seconds, code) in [
            (59i64, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(totp(secret, seconds * 1000), code, "at {seconds}");
        }
        // Lower case, spaces and padding are how people and apps write a secret.
        assert_eq!(totp("gezd gnbv gy3t qojq gezd gnbv gy3t qojq", 59_000), "287082");
        assert_eq!(totp("not base32!", 59_000), "");
        assert_eq!(totp("", 59_000), "");
    }

    #[test]
    fn a_secret_is_the_tokens_bytes_in_base32_and_reads_back() {
        // "12345678901234567890" in hex.
        assert_eq!(totp_secret("3132333435363738393031323334353637383930"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let secret = totp_secret("0123456789abcdef0123456789abcdef");
        assert_eq!(secret.len(), 26);
        assert_eq!(sha::hex(&base32_decode(&secret).unwrap()), "0123456789abcdef0123456789abcdef");
        assert_eq!(totp_secret("not hex"), "");
    }

    /// RFC 7636, appendix B.
    #[test]
    fn the_challenge_is_the_published_one() {
        assert_eq!(sha256_base64url("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn claims_are_read_from_the_middle_part_and_from_nothing_else() {
        // {"alg":"none"} . {"sub":"1234","email":"ada@example.com","email_verified":true,"exp":1900000000} . sig
        let token = format!(
            "{}.{}.sig",
            base64url(b"{\"alg\":\"none\"}"),
            base64url(b"{\"sub\":\"1234\",\"email\":\"ada@example.com\",\"email_verified\":true,\"exp\":1900000000}")
        );
        let claims = jwt_claims_unverified(&token);
        assert_eq!(claims.text("sub").as_deref(), Some("1234"));
        assert_eq!(claims.text("email").as_deref(), Some("ada@example.com"));
        assert_eq!(claims.flag("email_verified"), Some(true));
        assert_eq!(claims.int("exp"), Some(1_900_000_000));
        for bad in ["", "a.b", "a.b.c.d", "....", "a.!!!.c", "a.e30", &format!("x.{}.y", base64url(b"not json"))] {
            let claims = jwt_claims_unverified(bad);
            assert_eq!((claims.text("sub"), claims.flag("email_verified")), (None, None), "{bad}");
        }
    }
}
