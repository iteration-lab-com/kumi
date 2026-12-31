pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.items(cx.actor.id)?;
    let qtys: Vec<i64> = rows.iter().map(|r| r.qty).collect();
    let first: i64 = qtys.iter().next().unwrap_or(&0);
    Ok(Output { out: input.s, n: first })
}
