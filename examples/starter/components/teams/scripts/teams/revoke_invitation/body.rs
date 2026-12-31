pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(me) = cx.db.me(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if me.role == "member" {
        return Err(Error::Forbidden);
    }
    if cx.db.revoke(input.invitation, input.id)? == 0 {
        return Err(Error::NotFound);
    }
    Ok(Output { id: input.id })
}
