pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(me) = cx.db.me(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let Some(them) = cx.db.me(input.id, input.user_id)? else { return Err(Error::NotFound) };
    if them.role == "owner" {
        return Err(Error::OwnerStays);
    }
    let leaving = input.user_id == cx.actor.id;
    let may = leaving || me.role == "owner" || (me.role == "admin" && them.role == "member");
    if !may {
        return Err(Error::Forbidden);
    }
    cx.db.remove(input.id, input.user_id)?;
    Ok(Output { id: input.id })
}
