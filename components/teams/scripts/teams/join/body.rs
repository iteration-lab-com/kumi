pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let token = input.token.unwrap_or_default();
    // Looked up by the token's hash: a link that ran out, was used, or never was, finds nothing.
    let invitation = cx.db.invitation(&sha256_hex(&token), cx.now)?;
    Ok(Output { invitation, token })
}
