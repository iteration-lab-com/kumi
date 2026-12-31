// How many entries a page shows. The query fetches one more (LIMIT 51): keep the two together.
const PAGE: usize = 50;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut entries = cx.db.feed(cx.actor.id, input.before.unwrap_or(i64::MAX))?;
    let older = if entries.len() > PAGE { entries.get(PAGE - 1).map(|e| e.id) } else { None };
    entries.truncate(PAGE);
    Ok(Output { entries, older })
}
