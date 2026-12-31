pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    // With [api_keys] in kumi.toml the server has already turned a key into the caller:
    // `cx.actor` is whoever the key belongs to, exactly as it is for a session.
    Ok(Output { user_id: cx.actor.id })
}
