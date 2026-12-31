pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let token = input.token.unwrap_or_default();
    // Looked up by the token's hash: a link that ran out, was used, or never was, finds nothing.
    let valid = cx.db.link(&sha256_hex(&token), cx.now)?.is_some();
    Ok(Output { valid, token })
}
