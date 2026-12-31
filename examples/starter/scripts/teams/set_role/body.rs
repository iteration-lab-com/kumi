pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(me) = cx.db.me(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if me.role != "owner" {
        return Err(Error::Forbidden);
    }
    let Some(them) = cx.db.me(input.id, input.user_id)? else { return Err(Error::NotFound) };
    if them.role == "owner" {
        return Err(Error::OwnerStays);
    }
    cx.db.set(&input.role, input.id, input.user_id)?;
    Ok(Output { id: input.id, role: input.role })
}
