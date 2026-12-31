// The hash of a text, for secrets that are stored hashed: the same text gives the same 64
// hex characters in both engines, and another text another.
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let key = format!("ek_{}", input.s);
    let stored = sha256_hex(&key);
    let other = sha256_hex(&format!("{key}:{}", input.a));
    if stored == other {
        return Err(Error::Bad);
    }
    Ok(Output { out: format!("{stored} {other}"), n: stored.len() as i64 })
}
