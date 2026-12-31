pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let tok = input.token.trim();
    let valid = (tok.starts_with("ExponentPushToken[") || tok.starts_with("ExpoPushToken[")) && tok.ends_with(']');
    if !valid {
        return Err(Error::InvalidToken);
    }
    let platform = input.platform.as_deref().unwrap_or("unknown");
    cx.db.upsert(cx.actor.id, tok, platform, cx.now)?;
    Ok(Output { registered: true })
}
