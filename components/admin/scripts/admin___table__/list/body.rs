// How many rows a page shows. The query fetches one more (LIMIT 51): keep the two together.
const PAGE: usize = 50;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let q = input.q.unwrap_or_default();
    // The text is looked for anywhere in the column; `%`, `_` and `!` in it mean themselves.
    let pattern = format!("%{}%", q.replace('!', "!!").replace('%', "!%").replace('_', "!_"));
    let mut rows = cx.db.page(input.before.unwrap_or(i64::MAX), &q, &pattern)?;
    let older = if rows.len() > PAGE { rows.get(PAGE - 1).map(|r| r.id) } else { None };
    rows.truncate(PAGE);
    Ok(Output { rows, older, q })
}
