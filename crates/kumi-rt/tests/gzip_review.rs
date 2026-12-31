//! The gzip writer at the sizes where a length field could turn over (fourth review,
//! 2026-12-05). The writer makes one block with the fixed codes, so no 16-bit length is
//! written anywhere in the stream itself; what is checked is that this stays true in
//! practice: around 2^16 and 2^17 bytes the system's `gunzip` gives the input back, and the
//! trailer holds the CRC-32 and the length of the input, low byte first.
//!
//! 2^32 is out of reach of a test (the input and its compressed copy are held whole). By
//! reading: the trailer's length is `len as u32`, the low 32 bits, which is what RFC 1952
//! asks for; and places in the input are kept as `u32` + 1, so beyond 4 GiB a place wraps to
//! one more than a window away and is not taken for a match: larger output, never wrong.
//!
//!   cargo test -p kumi-rt --test gzip_review -- --nocapture
use kumi_rt::gzip::{crc32, gzip};
use std::io::Write;

/// What the system's `gunzip` makes of `z`, or `None` when there is none.
fn gunzip(z: &[u8]) -> Option<Vec<u8>> {
    let mut child = std::process::Command::new("gunzip")
        .arg("-c")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let z = z.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&z);
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    assert!(out.status.success(), "gunzip refused the stream: {}", String::from_utf8_lossy(&out.stderr));
    Some(out.stdout)
}

#[test]
fn the_trailer_and_the_stream_are_right_around_sixteen_and_seventeen_bits() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut checked = 0;
    for size in [65_534usize, 65_535, 65_536, 65_537, 65_538, 131_071, 131_072, 131_073, 262_144] {
        // Three kinds of input of exactly that size: nothing to find, much to find, and
        // rows of a page with a repeat that lies exactly a window back from the end.
        let noise: Vec<u8> = (0..size).map(|_| next() as u8).collect();
        let text: Vec<u8> = (0..size).map(|_| b'a' + (next() % 4) as u8).collect();
        let mut rows: Vec<u8> = "<tr><td>Design</td><td>10</td><td>90.00</td></tr>\n".bytes().cycle().take(size).collect();
        let tail: Vec<u8> = (0..300).map(|_| next() as u8).collect();
        rows[size - 300..].copy_from_slice(&tail);
        rows[size - 300 - 32_768..size - 32_768].copy_from_slice(&tail);
        for (kind, data) in [("noise", noise), ("text", text), ("rows", rows)] {
            let z = gzip(&data);
            assert_eq!(&z[..4], &[0x1f, 0x8b, 8, 0], "{kind} of {size}: the header");
            let (crc, len) = (&z[z.len() - 8..z.len() - 4], &z[z.len() - 4..]);
            assert_eq!(crc, crc32(&data).to_le_bytes(), "{kind} of {size}: the CRC in the trailer");
            assert_eq!(len, (size as u32).to_le_bytes(), "{kind} of {size}: the length in the trailer");
            if kind != "noise" {
                assert!(z.len() < size / 2, "{kind} of {size} was compressed to {} bytes", z.len());
            }
            match gunzip(&z) {
                Some(back) => {
                    assert!(back == data, "{kind} of {size}: gunzip gave back {} bytes that are not the input", back.len());
                    checked += 1;
                }
                None => println!("skipped: no gunzip on this machine, so {kind} of {size} was not read back"),
            }
        }
    }
    println!("{checked} streams read back by gunzip");
}
