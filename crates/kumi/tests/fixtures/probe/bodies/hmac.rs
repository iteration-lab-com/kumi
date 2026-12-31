// A signature a body makes for an outgoing request: the same key and text give the same 64
// hex characters in both engines, and another key another.
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let body = format!("{{\"n\":{}}}", input.a);
    let signed = format!("{}.{body}", cx.now / 1000);
    let signature = hmac_sha256_hex(&input.s, &signed);
    if signature == hmac_sha256_hex("another key", &signed) && input.s != "another key" {
        return Err(Error::Bad);
    }
    Ok(Output { out: format!("sha256={signature}"), n: signature.len() as i64 })
}
