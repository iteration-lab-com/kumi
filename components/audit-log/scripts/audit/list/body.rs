// How many entries a page shows. The query fetches one more (LIMIT 51): keep the two together.
const PAGE: usize = 50;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let filter = input.subject.unwrap_or_default();
    let mut entries = cx.db.entries(input.before.unwrap_or(i64::MAX), &filter)?;
    // An older page exists when the query found more than a page: it starts below the last entry shown.
    let older = if entries.len() > PAGE { entries.get(PAGE - 1).map(|e| e.id) } else { None };
    entries.truncate(PAGE);
    Ok(Output { entries, older, filter })
}
