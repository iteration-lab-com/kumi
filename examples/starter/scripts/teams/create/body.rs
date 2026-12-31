pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.add_team(&input.name, cx.actor.id, cx.now)?;
    let team = cx.db.newest(cx.actor.id)?;
    cx.db.add_owner(team.id, cx.actor.id, cx.now)?;
    Ok(Output { id: team.id })
}
