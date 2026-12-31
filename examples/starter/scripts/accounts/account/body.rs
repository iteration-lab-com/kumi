pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(user) = cx.db.me(cx.actor.id)? else { return Err(Error::Unauthorized) };
    let verified = user.verified_ms.is_some();
    Ok(Output { user, verified })
}
