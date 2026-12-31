pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let token = input.token.unwrap_or_default();
    let good = !token.is_empty() && cx.db.link(&sha256_hex(&token), cx.now)?.is_some();
    Ok(Output { good, token })
}
