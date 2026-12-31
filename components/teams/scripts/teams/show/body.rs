pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A team is shown to its members only; to anyone else it is not there.
    let Some(me) = cx.db.me(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let Some(team) = cx.db.team(input.id)? else { return Err(Error::NotFound) };
    let manages = me.role == "owner" || me.role == "admin";
    let invitations = if manages { cx.db.pending(input.id, cx.now)? } else { Vec::new() };
    let members = cx.db.members(input.id, cx.actor.id, &me.role)?;
    Ok(Output { team, members, invitations, owns: me.role == "owner", manages, my_role: me.role })
}
