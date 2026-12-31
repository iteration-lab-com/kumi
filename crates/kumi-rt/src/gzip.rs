//! gzip for answers.
//!
//! A deflate encoder (RFC 1951) with lazy LZ77 matching and per-block dynamic/fixed Huffman
//! coding, in a gzip wrapper (RFC 1952) with its CRC-32. No dependency. Tested against the
//! system's `gunzip` and bounded to constant matcher memory (`MATCHER_BYTES`) for any size.
//!
//! By default (`KUMI_GZIP` unset), public/unauthenticated text answers of at least `MIN`
//! bytes are compressed for requests that accept gzip (`!req.has_cookie() && !req.has_auth()`,
//! or `Cache-Control: public` static files): unauthenticated responses carry no per-user
//! secrets, so BREACH does not apply. `KUMI_GZIP=1` compresses authenticated answers too;
//! `KUMI_GZIP=0` switches compression off (e.g. behind a proxy that compresses). Live
//! streams are never compressed.
use crate::http::{Req, Resp};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

/// Answers shorter than this are sent as they are: there is little to save.
pub const MIN: usize = 1024;
const WINDOW: usize = 32 * 1024;
const MAX_MATCH: usize = 258;
const MIN_MATCH: usize = 3;
/// How many earlier places with the same first three bytes are tried for one match.
const CHAIN: usize = 48;
const HASH_BITS: u32 = 14;
/// Tokens buffered per DEFLATE block before choosing dynamic vs fixed Huffman and flushing.
const BLOCK_TOKENS: usize = 8192;
/// What the matcher holds while it works, for an answer of any size: the last place of each
/// hash, one window of chain links, and one fixed block of tokens (224 KB total).
pub const MATCHER_BYTES: usize = 4 * (1 << HASH_BITS) + 4 * WINDOW + 4 * BLOCK_TOKENS;

#[derive(Copy, Clone, PartialEq, Eq)]
enum Mode {
    Off,
    Public,
    All,
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("KUMI_GZIP").as_deref() {
        Ok("0") => Mode::Off,
        Ok("1") => Mode::All,
        _ => Mode::Public,
    })
}

/// True when `KUMI_GZIP` is not explicitly disabled (`KUMI_GZIP=0`).
pub fn on() -> bool {
    mode() != Mode::Off
}

/// True when `KUMI_GZIP=1` explicitly opts into compressing authenticated/private responses.
pub fn allows_private() -> bool {
    mode() == Mode::All
}

fn crc_table() -> &'static [u32; 256] {
    static T: OnceLock<[u32; 256]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *slot = c;
        }
        t
    })
}

/// CRC-32 as gzip uses it.
pub fn crc32(data: &[u8]) -> u32 {
    let t = crc_table();
    !data.iter().fold(!0u32, |c, b| t[((c ^ *b as u32) & 0xff) as usize] ^ (c >> 8))
}

/// Bits go out starting with the lowest of each byte.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    /// The lowest `count` bits of `value`, lowest first. At most 32 at a time.
    #[inline]
    fn put(&mut self, value: u32, count: u32) {
        self.acc |= (value as u64) << self.n;
        self.n += count;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// A Huffman code: its bits go out highest first.
    #[inline]
    fn code(&mut self, code: u32, len: u32) {
        self.put(code.reverse_bits() >> (32 - len), len);
    }
    /// A literal byte or the end-of-block mark or a length symbol, in the fixed code.
    #[inline]
    fn fixed_symbol(&mut self, sym: u32) {
        match sym {
            0..=143 => self.code(0x30 + sym, 8),
            144..=255 => self.code(0x190 + (sym - 144), 9),
            256..=279 => self.code(sym - 256, 7),
            _ => self.code(0xC0 + (sym - 280), 8),
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] =
    [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// The last entry of `base` that is not above `value`.
#[inline]
fn slot(base: &[u16], value: usize) -> usize {
    base.partition_point(|b| *b as usize <= value) - 1
}

#[inline]
fn hash(b: &[u8]) -> usize {
    (((b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32).wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
}

/// Compact LZ77 token packed into a u32:
/// - literal byte `b`: `b as u32` (`< 256`)
/// - match `(len, dist)`: `(1 << 31) | ((len as u32) << 16) | (dist as u32)`
#[inline]
fn tok_lit(b: u8) -> u32 {
    b as u32
}

#[inline]
fn tok_match(len: usize, dist: usize) -> u32 {
    (1u32 << 31) | ((len as u32) << 16) | (dist as u32)
}

/// Build canonical Huffman code lengths (`<= max_bits`) for `freqs`.
fn build_lengths(freqs: &[u32], max_bits: u32) -> Vec<u8> {
    let n = freqs.len();
    let mut lens = vec![0u8; n];
    let mut active: Vec<(u64, usize)> = freqs.iter().enumerate().filter_map(|(i, &f)| (f > 0).then_some((f as u64, i))).collect();
    if active.is_empty() {
        return lens;
    }
    if active.len() == 1 {
        lens[active[0].1] = 1;
        return lens;
    }
    // Build a standard binary Huffman tree.
    let mut nodes: Vec<(usize, usize)> = Vec::with_capacity(active.len() * 2);
    let mut heap: BinaryHeap<Reverse<(u64, usize)>> = BinaryHeap::with_capacity(active.len());
    for &(f, sym) in &active {
        let id = nodes.len();
        nodes.push((sym, usize::MAX)); // leaf: right == usize::MAX
        heap.push(Reverse((f, id)));
    }
    while heap.len() > 1 {
        let Reverse((f1, a)) = heap.pop().unwrap();
        let Reverse((f2, b)) = heap.pop().unwrap();
        let id = nodes.len();
        nodes.push((a, b));
        heap.push(Reverse((f1 + f2, id)));
    }
    let root = heap.pop().unwrap().0.1;
    let mut stack = vec![(root, 0u32)];
    let mut overflow = false;
    while let Some((id, depth)) = stack.pop() {
        let (l, r) = nodes[id];
        if r == usize::MAX {
            if depth > max_bits {
                lens[l] = max_bits as u8;
                overflow = true;
            } else {
                lens[l] = depth.max(1) as u8;
            }
        } else {
            stack.push((l, depth + 1));
            stack.push((r, depth + 1));
        }
    }
    if overflow {
        // Restore exact Kraft sum == 1 << max_bits after clamping long codes.
        let limit: i64 = 1i64 << max_bits;
        let mut kraft: i64 = active.iter().map(|&(_, s)| 1i64 << (max_bits - lens[s] as u32)).sum();
        // Lengthen the deepest symbols < max_bits (lowest frequency first) until kraft <= limit.
        crate::order::pairs(&mut active);
        while kraft > limit {
            let mut best = None;
            for &(_, s) in &active {
                if (lens[s] as u32) < max_bits {
                    match best {
                        None => best = Some(s),
                        Some(prev) if lens[s] > lens[prev] => best = Some(s),
                        _ => {}
                    }
                }
            }
            let s = best.unwrap();
            let old = 1i64 << (max_bits - lens[s] as u32);
            lens[s] += 1;
            kraft -= old / 2;
        }
        // Shorten highest-frequency symbols whenever it still fits inside limit.
        for &(_, s) in active.iter().rev() {
            while lens[s] > 1 {
                let add = 1i64 << (max_bits - lens[s] as u32);
                if kraft + add <= limit {
                    lens[s] -= 1;
                    kraft += add;
                } else {
                    break;
                }
            }
        }
    }
    lens
}

/// Canonical Huffman bit patterns from code lengths (RFC 1951 §3.2.2).
fn canonical_codes(lens: &[u8], max_bits: usize) -> Vec<u32> {
    let mut bl_count = [0u32; 16];
    for &l in lens {
        if l > 0 {
            bl_count[l as usize] += 1;
        }
    }
    let mut next_code = [0u32; 16];
    let mut code = 0u32;
    for bits in 1..=max_bits {
        code = (code + bl_count[bits - 1]) << 1;
        next_code[bits] = code;
    }
    let mut out = vec![0u32; lens.len()];
    for (i, &l) in lens.iter().enumerate() {
        if l > 0 {
            out[i] = next_code[l as usize];
            next_code[l as usize] += 1;
        }
    }
    out
}

/// Run-length encode lit/len + dist code lengths into the 19-symbol code-length alphabet.
fn rle_lengths(all: &[u8]) -> Vec<(u8, u8, u8)> {
    // Each entry: (symbol 0..18, extra_bits_value, extra_bits_count).
    let mut out = Vec::with_capacity(all.len());
    let mut i = 0;
    while i < all.len() {
        let v = all[i];
        let mut run = 1usize;
        while i + run < all.len() && all[i + run] == v {
            run += 1;
        }
        if v == 0 {
            let mut left = run;
            while left >= 11 {
                let n = left.min(138);
                out.push((18, (n - 11) as u8, 7));
                left -= n;
            }
            if left >= 3 {
                out.push((17, (left - 3) as u8, 3));
                left = 0;
            }
            for _ in 0..left {
                out.push((0, 0, 0));
            }
        } else {
            out.push((v, 0, 0));
            let mut left = run - 1;
            while left >= 3 {
                let n = left.min(6);
                out.push((16, (n - 3) as u8, 2));
                left -= n;
            }
            for _ in 0..left {
                out.push((v, 0, 0));
            }
        }
        i += run;
    }
    out
}

fn fixed_ll_bits(sym: usize) -> u32 {
    match sym {
        0..=143 => 8,
        144..=255 => 9,
        256..=279 => 7,
        _ => 8,
    }
}

fn flush_block(w: &mut Bits, tokens: &[u32], last: bool) {
    let mut ll_freq = [0u32; 286];
    let mut d_freq = [0u32; 30];
    ll_freq[256] = 1; // end-of-block
    for &t in tokens {
        if t & (1 << 31) == 0 {
            ll_freq[t as usize] += 1;
        } else {
            let len = ((t >> 16) & 0x7fff) as usize;
            let dist = (t & 0xffff) as usize;
            let l = if len == MAX_MATCH { 28 } else { slot(&LEN_BASE, len) };
            let d = slot(&DIST_BASE, dist);
            ll_freq[257 + l] += 1;
            d_freq[d] += 1;
        }
    }
    // Fixed Huffman bit cost (excluding extra bits, which are identical in both modes).
    let fixed_bits: u64 =
        3 + ll_freq.iter().enumerate().map(|(s, &f)| f as u64 * fixed_ll_bits(s) as u64).sum::<u64>() + d_freq.iter().map(|&f| f as u64 * 5).sum::<u64>();

    // Build dynamic Huffman trees and compute exact bit cost.
    let ll_lens = build_lengths(&ll_freq, 15);
    let mut d_lens = build_lengths(&d_freq, 15);
    if d_lens.iter().all(|&l| l == 0) {
        d_lens[0] = 1;
    }
    let hlit = ll_lens.iter().rposition(|&l| l > 0).unwrap_or(256).max(256) + 1;
    let hdist = d_lens.iter().rposition(|&l| l > 0).unwrap_or(0) + 1;
    let mut combined = Vec::with_capacity(hlit + hdist);
    combined.extend_from_slice(&ll_lens[..hlit]);
    combined.extend_from_slice(&d_lens[..hdist]);
    let rle = rle_lengths(&combined);
    let mut cl_freq = [0u32; 19];
    for &(sym, _, _) in &rle {
        cl_freq[sym as usize] += 1;
    }
    let cl_lens = build_lengths(&cl_freq, 7);
    let hclen = CL_ORDER.iter().rposition(|&idx| cl_lens[idx] > 0).unwrap_or(3).max(3) + 1;
    let dyn_header_bits: u64 = 3 + 5 + 5 + 4 + (hclen as u64) * 3 + rle.iter().map(|&(s, _, ex)| cl_lens[s as usize] as u64 + ex as u64).sum::<u64>();
    let dyn_data_bits: u64 = ll_freq.iter().enumerate().map(|(s, &f)| f as u64 * ll_lens[s] as u64).sum::<u64>()
        + d_freq.iter().enumerate().map(|(s, &f)| f as u64 * d_lens[s] as u64).sum::<u64>();

    w.put(if last { 1 } else { 0 }, 1);
    if dyn_header_bits + dyn_data_bits < fixed_bits {
        // Dynamic Huffman block (BTYPE = 2).
        w.put(2, 2);
        w.put((hlit - 257) as u32, 5);
        w.put((hdist - 1) as u32, 5);
        w.put((hclen - 4) as u32, 4);
        for &idx in &CL_ORDER[..hclen] {
            w.put(cl_lens[idx] as u32, 3);
        }
        let cl_codes = canonical_codes(&cl_lens, 7);
        for &(sym, extra, extra_bits) in &rle {
            w.code(cl_codes[sym as usize], cl_lens[sym as usize] as u32);
            if extra_bits > 0 {
                w.put(extra as u32, extra_bits as u32);
            }
        }
        let ll_codes = canonical_codes(&ll_lens, 15);
        let d_codes = canonical_codes(&d_lens, 15);
        for &t in tokens {
            if t & (1 << 31) == 0 {
                let s = t as usize;
                w.code(ll_codes[s], ll_lens[s] as u32);
            } else {
                let len = ((t >> 16) & 0x7fff) as usize;
                let dist = (t & 0xffff) as usize;
                let l = if len == MAX_MATCH { 28 } else { slot(&LEN_BASE, len) };
                let s = 257 + l;
                w.code(ll_codes[s], ll_lens[s] as u32);
                w.put((len - LEN_BASE[l] as usize) as u32, LEN_EXTRA[l] as u32);
                let d = slot(&DIST_BASE, dist);
                w.code(d_codes[d], d_lens[d] as u32);
                w.put((dist - DIST_BASE[d] as usize) as u32, DIST_EXTRA[d] as u32);
            }
        }
        w.code(ll_codes[256], ll_lens[256] as u32);
    } else {
        // Fixed Huffman block (BTYPE = 1).
        w.put(1, 2);
        for &t in tokens {
            if t & (1 << 31) == 0 {
                w.fixed_symbol(t);
            } else {
                let len = ((t >> 16) & 0x7fff) as usize;
                let dist = (t & 0xffff) as usize;
                let l = if len == MAX_MATCH { 28 } else { slot(&LEN_BASE, len) };
                w.fixed_symbol(257 + l as u32);
                w.put((len - LEN_BASE[l] as usize) as u32, LEN_EXTRA[l] as u32);
                let d = slot(&DIST_BASE, dist);
                w.code(d as u32, 5);
                w.put((dist - DIST_BASE[d] as usize) as u32, DIST_EXTRA[d] as u32);
            }
        }
        w.fixed_symbol(256);
    }
}

#[inline]
fn find_match(data: &[u8], i: usize, head: &[u32], prev: &[u32]) -> (usize, usize) {
    if i + MIN_MATCH > data.len() {
        return (0, 0);
    }
    let h = hash(&data[i..]);
    let limit = MAX_MATCH.min(data.len() - i);
    let mut at = head[h] as usize;
    let mut tries = CHAIN;
    let (mut best_len, mut best_dist) = (0usize, 0usize);
    while at > 0 && tries > 0 {
        let p = at - 1;
        if i - p > WINDOW {
            break;
        }
        if best_len < MIN_MATCH || data[p + best_len] == data[i + best_len] {
            let len = data[p..].iter().zip(&data[i..i + limit]).take_while(|(a, b)| a == b).count();
            if len > best_len {
                (best_len, best_dist) = (len, i - p);
                if len == limit {
                    break;
                }
            }
        }
        at = prev[p & (WINDOW - 1)] as usize;
        tries -= 1;
    }
    (best_len, best_dist)
}

/// The deflate stream for `data`, written in dynamic/fixed Huffman blocks.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    deflate_onto(Vec::with_capacity(data.len() / 2 + 16), data)
}

/// The deflate stream for `data`, written after what `out` already holds.
fn deflate_onto(out: Vec<u8>, data: &[u8]) -> Vec<u8> {
    let mut w = Bits { out, acc: 0, n: 0 };
    if data.is_empty() {
        w.put(1, 1);
        w.put(1, 2);
        w.fixed_symbol(256);
        return w.finish();
    }
    let mut head = vec![0u32; 1 << HASH_BITS];
    let mut prev = vec![0u32; WINDOW.min(data.len())];
    let mut tokens = Vec::with_capacity(BLOCK_TOKENS.min(data.len()));
    let mut i = 0;
    while i < data.len() {
        let (mut best_len, mut best_dist) = find_match(data, i, &head, &prev);
        if i + MIN_MATCH <= data.len() {
            let h = hash(&data[i..]);
            prev[i & (WINDOW - 1)] = head[h];
            head[h] = i as u32 + 1;
        }
        // Lazy match: when a short match is found, check whether starting one byte later gives a longer match.
        if (MIN_MATCH..32).contains(&best_len) && i + 1 + MIN_MATCH <= data.len() {
            let (next_len, next_dist) = find_match(data, i + 1, &head, &prev);
            if next_len > best_len + 1 {
                tokens.push(tok_lit(data[i]));
                i += 1;
                let h = hash(&data[i..]);
                prev[i & (WINDOW - 1)] = head[h];
                head[h] = i as u32 + 1;
                best_len = next_len;
                best_dist = next_dist;
                if tokens.len() == BLOCK_TOKENS {
                    flush_block(&mut w, &tokens, false);
                    tokens.clear();
                }
            }
        }
        if best_len >= MIN_MATCH {
            tokens.push(tok_match(best_len, best_dist));
            for k in i + 1..i + best_len {
                if k + MIN_MATCH <= data.len() {
                    let h = hash(&data[k..]);
                    prev[k & (WINDOW - 1)] = head[h];
                    head[h] = k as u32 + 1;
                }
            }
            i += best_len;
        } else {
            tokens.push(tok_lit(data[i]));
            i += 1;
        }
        if tokens.len() == BLOCK_TOKENS && i < data.len() {
            flush_block(&mut w, &tokens, false);
            tokens.clear();
        }
    }
    flush_block(&mut w, &tokens, true);
    w.finish()
}

/// `data` as a gzip file: what `Content-Encoding: gzip` promises.
#[cold]
#[inline(never)]
pub fn gzip(data: &[u8]) -> Vec<u8> {
    // No name, no time (the same bytes give the same file), an unknown system.
    // Written in one piece, with room for half the input: there is no second copy of the
    // compressed stream on the way.
    let mut out = Vec::with_capacity(data.len() / 2 + 34);
    out.extend_from_slice(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255]);
    let mut out = deflate_onto(out, data);
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// Whether an `Accept-Encoding` header takes gzip: it names `gzip` (or `*`) without `q=0`.
pub fn accepted(accept_encoding: &str) -> bool {
    accept_encoding.split(',').any(|part| {
        let mut bits = part.split(';').map(str::trim);
        let name = bits.next().unwrap_or("");
        let refused = bits.any(|p| p.strip_prefix("q=").is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0)));
        (name.eq_ignore_ascii_case("gzip") || name == "*") && !refused
    })
}

/// Text that compresses. A live stream is never one of these.
pub(crate) fn text(ctype: &str) -> bool {
    !ctype.starts_with("text/event-stream")
        && (ctype.starts_with("text/")
            || ctype.starts_with("application/json")
            || ctype.starts_with("application/xml")
            || ctype.starts_with("application/javascript")
            || ctype.starts_with("image/svg+xml"))
}

fn header<'a>(resp: &'a Resp, name: &str) -> Option<&'a str> {
    resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Compressed copies of the answers that never change (static files), by their tag.
fn kept() -> &'static Mutex<HashMap<String, Arc<Vec<u8>>>> {
    static KEPT: OnceLock<Mutex<HashMap<String, Arc<Vec<u8>>>>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// For an answer on its way out: compress text answers of at least `MIN` bytes for requests
/// that accept gzip. Under the default mode (`KUMI_GZIP` unset), only public static files
/// and unauthenticated responses (`!req.has_cookie() && !req.has_auth()`) are compressed so
/// per-user secrets are never exposed to BREACH; `KUMI_GZIP=1` compresses authenticated
/// responses too; `KUMI_GZIP=0` disables compression.
pub fn encode(req: &Req, mut resp: Resp) -> Resp {
    let m = mode();
    if m == Mode::Off || resp.body.len() < MIN || !text(resp.ctype) || matches!(resp.status, 204 | 304) || header(&resp, "content-encoding").is_some() {
        return resp;
    }
    let is_public_static = header(&resp, "cache-control").is_some_and(|c| c.starts_with("public"));
    if m == Mode::Public && !is_public_static && (req.has_cookie() || req.has_auth() || req.has_actor()) {
        return resp;
    }
    if !req.has_accept_encoding() {
        if m == Mode::All || is_public_static {
            match resp.headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("vary")) {
                Some((_, v)) if !v.to_ascii_lowercase().contains("accept-encoding") => v.push_str(", accept-encoding"),
                Some(_) => {}
                None => resp.headers.push(("vary".into(), "accept-encoding".into())),
            }
        }
        return resp;
    }
    match resp.headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("vary")) {
        Some((_, v)) if !v.to_ascii_lowercase().contains("accept-encoding") => v.push_str(", accept-encoding"),
        Some(_) => {}
        None => resp.headers.push(("vary".into(), "accept-encoding".into())),
    }
    if !req.header("accept-encoding").is_some_and(accepted) {
        return resp;
    }
    // A file that is the same for everyone is compressed once and kept.
    let fixed = is_public_static.then(|| header(&resp, "etag").map(str::to_string)).flatten();
    let body = match &fixed {
        Some(tag) => {
            let have = kept().lock().unwrap_or_else(|e| e.into_inner()).get(tag).cloned();
            match have {
                Some(z) => z.as_ref().clone(),
                None => {
                    let z = gzip(&resp.body);
                    let mut kept = kept().lock().unwrap_or_else(|e| e.into_inner());
                    if kept.len() < 4096 {
                        kept.insert(tag.clone(), Arc::new(z.clone()));
                    }
                    z
                }
            }
        }
        None => gzip(&resp.body),
    };
    // The compressed bytes are another representation: its tag says so.
    if let Some((_, tag)) = resp.headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("etag"))
        && let Some(inner) = tag.strip_suffix('"').map(str::to_string)
    {
        *tag = format!("{inner}{}\"", crate::etag::GZIP_MARK);
    }
    resp.body = body;
    resp.headers.push(("content-encoding".into(), "gzip".into()));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// What the system's `gunzip` makes of `z`, or `None` when there is no `gunzip`.
    fn gunzip(z: &[u8]) -> Option<Vec<u8>> {
        let mut child = std::process::Command::new("gunzip")
            .arg("-c")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        let input = z.to_vec();
        let feed = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let out = child.wait_with_output().ok()?;
        let _ = feed.join();
        assert!(out.status.success(), "gunzip refused the file: {}", String::from_utf8_lossy(&out.stderr));
        Some(out.stdout)
    }

    fn rng(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *seed >> 33
    }

    #[test]
    fn crc32_matches_the_published_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn gunzip_gives_back_every_input() {
        let mut inputs: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"a".to_vec(),
            b"ab".to_vec(),
            b"abc".to_vec(),
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
            vec![0u8; 100_000],
            (0..=255u8).collect(),
            (0..70_000).map(|i| (i % 251) as u8).collect(),
            "<tr><td>Design</td><td>10</td><td>90.00</td></tr>\n".repeat(400).into_bytes(),
            "Grüße, 世界! ".repeat(999).into_bytes(),
        ];
        // Runs of every length around the longest match, at the start and after other bytes.
        for n in [3usize, 4, 257, 258, 259, 260, 515, 516, 517, 1000] {
            inputs.push(vec![b'x'; n]);
            let mut v = b"lead ".to_vec();
            v.extend(std::iter::repeat_n(b'y', n));
            v.extend_from_slice(b" tail");
            inputs.push(v);
        }
        // The same piece again at every distance around the window's edge.
        for gap in [1usize, 2, 3, 255, 4095, 32_765, 32_766, 32_767, 32_768, 32_769, 40_000] {
            let mut seed = gap as u64;
            let piece: Vec<u8> = (0..40).map(|_| rng(&mut seed) as u8).collect();
            let mut v = piece.clone();
            v.extend((0..gap.saturating_sub(piece.len())).map(|_| rng(&mut seed) as u8));
            v.extend_from_slice(&piece);
            inputs.push(v);
        }
        // Random bytes (nothing to find), and random text over small alphabets (much to find).
        let mut seed = 42u64;
        for round in 0..60 {
            let len = (rng(&mut seed) % 5000) as usize + if round % 10 == 0 { 120_000 } else { 0 };
            let letters = [2u64, 4, 16, 64, 256][round % 5];
            inputs.push((0..len).map(|_| (rng(&mut seed) % letters) as u8 + if letters < 256 { b'a' } else { 0 }).collect());
        }
        // Pieces copied from earlier in the input, at every distance and length: what a
        // page of rows looks like to the matcher, with the window's edge crossed often.
        for round in 0..150u64 {
            let mut seed = 1000 + round;
            let mut v: Vec<u8> = (0..64).map(|_| rng(&mut seed) as u8).collect();
            let want = 2_000 + (rng(&mut seed) % 70_000) as usize;
            while v.len() < want {
                if rng(&mut seed).is_multiple_of(3) {
                    let n = rng(&mut seed) % 40;
                    v.extend((0..n).map(|_| (rng(&mut seed) % 7) as u8 + b'0'));
                } else {
                    let back = 1 + (rng(&mut seed) as usize % v.len().min(40_000));
                    let n = 1 + rng(&mut seed) as usize % 600;
                    let from = v.len() - back;
                    for k in 0..n {
                        v.push(v[from + k]);
                    }
                }
            }
            inputs.push(v);
        }
        let mut checked = 0;
        for input in &inputs {
            let z = gzip(input);
            assert_eq!(z[..4], [0x1f, 0x8b, 8, 0]);
            let Some(back) = gunzip(&z) else {
                println!("skipped: gunzip not found, so the gzip encoder was NOT checked against it");
                return;
            };
            assert!(back == *input, "an input of {} bytes came back as {} bytes", input.len(), back.len());
            checked += 1;
        }
        assert_eq!(checked, inputs.len());
        // Text gets smaller; the same input gives the same file.
        let page = "<tr><td>Design</td><td>10</td><td>90.00</td></tr>\n".repeat(400);
        assert!(gzip(page.as_bytes()).len() * 10 < page.len());
        assert_eq!(gzip(page.as_bytes()), gzip(page.as_bytes()));
    }

    #[test]
    fn accept_encoding_is_read_with_its_weights() {
        for yes in ["gzip", "gzip, deflate, br", "br;q=1.0, gzip;q=0.8, *;q=0.1", "GZIP", "*", "deflate, gzip;q=0.001"] {
            assert!(accepted(yes), "{yes}");
        }
        for no in ["", "identity", "br, deflate", "gzip;q=0", "gzip; q=0.0, br", "x-gzip-ish"] {
            assert!(!accepted(no), "{no}");
        }
    }

    #[test]
    fn only_text_is_compressed_and_never_a_stream() {
        for yes in ["text/html; charset=utf-8", "text/css", "application/json", "text/javascript", "image/svg+xml", "text/plain"] {
            assert!(text(yes), "{yes}");
        }
        for no in ["text/event-stream", "image/png", "font/woff2", "image/x-icon", "application/octet-stream"] {
            assert!(!text(no), "{no}");
        }
    }
}
