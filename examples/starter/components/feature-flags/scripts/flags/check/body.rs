pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Asking a flag: no query, no error to handle. A script that works for a team asks
    // `cx.flags.on_for_team(name, team_id)`, one that cares about nobody in particular `cx.flags.on(name)`.
    let on = cx.flags.on_for_user(&input.name, cx.actor.id);
    Ok(Output { name: input.name, on })
}
