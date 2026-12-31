// How many deliveries a page shows. The query fetches one more (LIMIT 51): keep the two together.
const PAGE: usize = 50;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(endpoint) = cx.db.endpoint(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let mut deliveries = cx.db.log(input.id, input.before.unwrap_or(i64::MAX))?;
    let older = if deliveries.len() > PAGE { deliveries.get(PAGE - 1).map(|d| d.id) } else { None };
    deliveries.truncate(PAGE);
    Ok(Output { endpoint, deliveries, older })
}
