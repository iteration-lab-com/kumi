//! What password authentication needs: MD5, PBKDF2, base64 and the SCRAM-SHA-256 exchange.
use crate::sha::{hmac, same, sha256};

const MD5_SHIFT: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11,
    16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const MD5_K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122,
    0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6,
    0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60,
    0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039,
    0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

/// MD5, only for servers that still ask for the `md5` password method.
pub fn md5(data: &[u8]) -> [u8; 16] {
    let mut h: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_le_bytes());
    // MD5 as RFC 1321 writes it; left as it is.
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for block in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let x = a.wrapping_add(f).wrapping_add(MD5_K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(x.rotate_left(MD5_SHIFT[i]));
        }
        h = [h[0].wrapping_add(a), h[1].wrapping_add(b), h[2].wrapping_add(c), h[3].wrapping_add(d)];
    }
    let mut out = [0u8; 16];
    for (i, w) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// The answer to an MD5 password request: `md5` + hex(md5(hex(md5(password + user)) + salt)).
pub fn md5_password(user: &str, password: &str, salt: &[u8]) -> String {
    let inner = crate::sha::hex(&md5(format!("{password}{user}").as_bytes()));
    let mut salted = inner.into_bytes();
    salted.extend_from_slice(salt);
    format!("md5{}", crate::sha::hex(&md5(&salted)))
}

/// PBKDF2 with HMAC-SHA-256, one block of output (32 bytes).
pub fn pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut first = salt.to_vec();
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac(password, &first);
    let mut out = u;
    for _ in 1..rounds {
        u = hmac(password, &u);
        for (o, x) in out.iter_mut().zip(u) {
            *o ^= x;
        }
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(B64[(n >> 18) as usize & 63] as char);
        s.push(B64[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    s
}

pub fn unb64(text: &str) -> Option<Vec<u8>> {
    let t = text.trim_end_matches('=').as_bytes();
    if !text.len().is_multiple_of(4) || text.len() - t.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(t.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in t {
        acc = acc << 6 | B64.iter().position(|&x| x == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Random bytes from the operating system, for nonces and private names.
pub fn random(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut b = vec![0u8; n];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_ok() {
        return b;
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut rng =
        crate::run::Rng::new(crate::run::fresh_seed() ^ COUNTER.fetch_add(0x9E37_79B9, std::sync::atomic::Ordering::Relaxed) ^ std::process::id() as u64);
    for x in b.iter_mut() {
        *x = rng.next() as u8;
    }
    b
}

/// The most password-hashing rounds a server may ask for in SCRAM.
pub const MAX_SCRAM_ROUNDS: u32 = 1_000_000;
/// The fewest, for a database reached over a network. The count comes from a server that has
/// proved nothing yet, and the proof the client sends back is what someone answering for the
/// database would guess the password from: at one round a guess costs one hash. 4,096 is
/// PostgreSQL's default and the least RFC 7677 recommends. A database on this machine may ask
/// for fewer (`Scram::on_this_machine`): the server kumi runs for development asks for one,
/// with a random password that no number of guesses finds.
pub const MIN_SCRAM_ROUNDS: u32 = 4096;

/// The client side of SCRAM-SHA-256 and SCRAM-SHA-256-PLUS (RFC 5802, 7677, and 5929).
/// The password is used as given: it is not normalized with SASLprep, so a password with
/// characters SASLprep would change (some non-ASCII spaces and compatibility forms) will not match.
pub struct Scram {
    password: String,
    nonce: String,
    first_bare: String,
    /// Base64-encoded channel-binding `c=` attribute (`biws` for `n,,`, or
    /// `b64("p=tls-server-end-point,," || cert_hash)` for SCRAM-SHA-256-PLUS).
    channel_binding_c: String,
    server_signature: Option<[u8; 32]>,
    verified: bool,
    /// The fewest hashing rounds the server may ask for.
    min_rounds: u32,
}

impl Scram {
    /// Returns the exchange and the client-first message without channel binding. PostgreSQL
    /// ignores the user name here (it takes it from the startup message), so callers pass `""`.
    #[cfg(test)]
    pub fn start(user: &str, password: &str, nonce: &str) -> (Scram, String) {
        Self::start_with_binding(user, password, nonce, None)
    }

    /// Returns the exchange and the client-first message, optionally bound to the TLS leaf
    /// certificate hash (RFC 5929 `tls-server-end-point` for `SCRAM-SHA-256-PLUS`).
    pub fn start_with_binding(user: &str, password: &str, nonce: &str, binding: Option<&[u8]>) -> (Scram, String) {
        let first_bare = format!("n={},r={nonce}", user.replace('=', "=3D").replace(',', "=2C"));
        let (gs2_header, channel_binding_c) = match binding {
            Some(cb) => {
                let hdr = "p=tls-server-end-point,,";
                let mut raw = Vec::with_capacity(hdr.len() + cb.len());
                raw.extend_from_slice(hdr.as_bytes());
                raw.extend_from_slice(cb);
                (hdr, b64(&raw))
            }
            // "biws" is base64 of the header `n,,`: no channel binding.
            None => ("n,,", "biws".to_string()),
        };
        let first = format!("{gs2_header}{first_bare}");
        (
            Scram {
                password: password.to_string(),
                nonce: nonce.to_string(),
                first_bare,
                channel_binding_c,
                server_signature: None,
                verified: false,
                min_rounds: MIN_SCRAM_ROUNDS,
            },
            first,
        )
    }

    /// The database is on this machine, where whoever answers for it is already here: it may
    /// ask for as few hashing rounds as it likes.
    pub fn on_this_machine(&mut self) {
        self.min_rounds = 1;
    }

    /// Takes the server-first message, returns the client-final message.
    pub fn respond(&mut self, server_first: &str) -> Result<String, String> {
        let (mut nonce, mut salt, mut rounds) = (None, None, None);
        for part in server_first.split(',') {
            match part.split_once('=') {
                Some(("r", v)) => nonce = Some(v),
                Some(("s", v)) => salt = unb64(v),
                Some(("i", v)) => rounds = v.parse::<u32>().ok(),
                Some(("m", _)) => return Err("the server asked for a SCRAM extension this driver does not know".into()),
                _ => {}
            }
        }
        let (Some(nonce), Some(salt), Some(rounds)) = (nonce, salt, rounds) else { return Err("malformed SCRAM message from the server".into()) };
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() {
            return Err("the server's SCRAM nonce does not extend ours".into());
        }
        // Every round is work for this side, and the count comes from a server that has not
        // proved anything yet. PostgreSQL's default is 4,096.
        if rounds > MAX_SCRAM_ROUNDS {
            return Err(format!("the server asked for {rounds} SCRAM iterations; at most {MAX_SCRAM_ROUNDS} are accepted"));
        }
        if rounds < self.min_rounds {
            return Err(format!(
                "the server asked for {rounds} SCRAM iterations; from a database on another machine fewer than {MIN_SCRAM_ROUNDS} are refused, because the answer would make the password cheap to guess for whoever receives it. If the database itself is set that low (scram_iterations), raise it and set the user's password again"
            ));
        }
        let salted = pbkdf2(self.password.as_bytes(), &salt, rounds);
        let client_key = hmac(&salted, b"Client Key");
        let stored_key = sha256(&client_key);
        let without_proof = format!("c={},r={nonce}", self.channel_binding_c);
        let auth = format!("{},{server_first},{without_proof}", self.first_bare);
        let signature = hmac(&stored_key, auth.as_bytes());
        let mut proof = client_key;
        for (p, s) in proof.iter_mut().zip(signature) {
            *p ^= s;
        }
        self.server_signature = Some(hmac(&hmac(&salted, b"Server Key"), auth.as_bytes()));
        Ok(format!("{without_proof},p={}", b64(&proof)))
    }

    /// Takes the server-final message and checks that the server knows the password too.
    pub fn finish(&mut self, server_final: &str) -> Result<(), String> {
        if let Some(e) = server_final.strip_prefix("e=") {
            return Err(format!("SCRAM authentication failed: {e}"));
        }
        let got = server_final.split(',').find_map(|p| p.strip_prefix("v=")).and_then(unb64);
        match (got, self.server_signature) {
            (Some(got), Some(want)) if same(&got, &want) => {
                self.verified = true;
                Ok(())
            }
            _ => Err("the server's SCRAM signature is wrong: it does not know the password".into()),
        }
    }

    pub fn verified(&self) -> bool {
        self.verified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sha::hex;

    #[test]
    fn md5_vectors() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex(&md5(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890")), "57edf4a22be3c955ac49da2e2107b67a");
        assert_eq!(hex(&md5(&[b'a'; 119])).len(), 32);
    }

    #[test]
    fn pbkdf2_vectors() {
        assert_eq!(hex(&pbkdf2(b"password", b"salt", 1)), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
        assert_eq!(hex(&pbkdf2(b"password", b"salt", 2)), "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43");
        assert_eq!(hex(&pbkdf2(b"password", b"salt", 4096)), "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a");
    }

    #[test]
    fn base64_round_trip() {
        for (plain, coded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(b64(plain.as_bytes()), coded);
            assert_eq!(unb64(coded).unwrap(), plain.as_bytes());
        }
        assert_eq!(unb64("Zm9v!A=="), None);
        assert_eq!(unb64("Zg="), None);
    }

    /// The example exchange from RFC 7677.
    #[test]
    fn scram_vector() {
        let (mut s, first) = Scram::start("user", "pencil", "rOprNGfwEbeRWgbNEkqO");
        assert_eq!(first, "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let last = s.respond("r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096").unwrap();
        assert_eq!(last, "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=");
        assert!(s.finish("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=").is_ok());
        assert!(s.verified());
        let (mut bad, _) = Scram::start("user", "pencil", "rOprNGfwEbeRWgbNEkqO");
        bad.respond("r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096").unwrap();
        assert!(bad.finish("v=AAAATRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=").is_err());
        assert!(!bad.verified());
        let (mut replay, _) = Scram::start("user", "pencil", "abc");
        assert!(replay.respond("r=xyz,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096").is_err());
    }

    /// How many rounds a server may ask for: at least 4,096 over a network, any number on
    /// this machine, never none and never more than a million.
    #[test]
    fn scram_rounds_have_a_floor_and_a_ceiling() {
        let first = |rounds: &str| format!("r=abcSERVER,s=W22ZaJ0SNY7soEsUEjb6gQ==,i={rounds}");
        for few in ["1", "2", "4095"] {
            let err = Scram::start("", "pencil", "abc").0.respond(&first(few)).unwrap_err();
            assert!(err.contains("fewer than 4096 are refused") && err.contains("scram_iterations"), "{err}");
            let mut near = Scram::start("", "pencil", "abc").0;
            near.on_this_machine();
            assert!(near.respond(&first(few)).is_ok(), "{few} rounds on this machine");
        }
        assert!(Scram::start("", "pencil", "abc").0.respond(&first("4096")).is_ok());
        for never in ["0", "1000001", "4294967295", "4294967296", "-1", "", "x"] {
            let mut near = Scram::start("", "pencil", "abc").0;
            near.on_this_machine();
            assert!(near.respond(&first(never)).is_err(), "{never} rounds");
            assert!(Scram::start("", "pencil", "abc").0.respond(&first(never)).is_err(), "{never} rounds");
        }
    }

    #[test]
    fn scram_plus_channel_binding() {
        let cert_hash = crate::sha::sha256(b"fake-der-leaf-cert");
        let (mut s, first) = Scram::start_with_binding("user", "pencil", "rOprNGfwEbeRWgbNEkqO", Some(&cert_hash));
        assert_eq!(first, "p=tls-server-end-point,,n=user,r=rOprNGfwEbeRWgbNEkqO");
        let last = s.respond("r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096").unwrap();
        let mut expected_cb = b"p=tls-server-end-point,,".to_vec();
        expected_cb.extend_from_slice(&cert_hash);
        let expected_c = format!("c={},r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=", b64(&expected_cb));
        assert!(last.starts_with(&expected_c), "{last}");
    }

    #[test]
    fn md5_password_shape() {
        let p = md5_password("kumi", "secret", &[1, 2, 3, 4]);
        assert!(p.starts_with("md5") && p.len() == 35);
    }
}
