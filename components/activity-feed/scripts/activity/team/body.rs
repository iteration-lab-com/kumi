// How many entries a page shows. The query fetches one more (LIMIT 51): keep the two together.
const PAGE: usize = 50;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // A team's id in an address is a claim, not a right: only its members read its feed.
    if !member(cx, input.id)? {
        return Err(Error::Forbidden);
    }
    let mut entries = cx.db.feed(input.id, input.before.unwrap_or(i64::MAX))?;
    let older = if entries.len() > PAGE { entries.get(PAGE - 1).map(|e| e.id) } else { None };
    entries.truncate(PAGE);
    Ok(Output { entries, older, team_id: input.id })
}

/// Whether the caller is in the team. The component cannot know what a team is in your app,
/// so as copied the answer is no and this page refuses everyone. Add the query your app
/// decides membership with and ask it here (README, "A team's feed"); with the `teams`
/// component:
///
///     Ok(cx.db.me(team_id, cx.actor.id)?.is_some())
fn member(cx: &mut Cx, team_id: i64) -> Result<bool, Error> {
    let _ = (cx.actor.id, team_id);
    Ok(false)
}
