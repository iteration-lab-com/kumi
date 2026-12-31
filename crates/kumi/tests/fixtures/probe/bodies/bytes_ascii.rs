pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // Bytes are `u8`: a byte literal, the bytes of a string, and what `u8` knows of ASCII.
    let s = input.s.as_str();
    let digits = s.bytes().filter(|b| b.is_ascii_digit()).count() as i64;
    let plain = s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ' || b == b'.');
    let shouted: String = s.bytes().filter(|b| b.is_ascii()).map(|b| b.to_ascii_uppercase() as char).collect();
    let kinds: Vec<(bool, bool, bool, bool)> =
        s.bytes().take(3).map(|b| (b.is_ascii_alphabetic(), b.is_ascii_whitespace(), b.is_ascii_punctuation(), b.is_ascii_alphanumeric())).collect();
    let next = (b'a' + (input.b.rem_euclid(26) as u8)) as char;
    let quote = b'\'' as i64 + b'\n' as i64 + b'\\' as i64;
    // 200 + 100 does not fit a byte.
    let sum = if input.b > 60 { b'\xc8' as i64 } else { (b'z' + (input.b.rem_euclid(200) as u8)) as i64 };
    Ok(Output { out: format!("{plain} {shouted} {:?} {next} {quote}", kinds), n: digits + sum })
}
