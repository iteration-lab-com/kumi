pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.items(cx.actor.id)?;
    let qtys: Vec<i64> = rows.iter().map(|r| r.qty).collect();
    let big = qtys.iter().filter(|q| *q > input.b).count();
    Ok(Output { out: input.s, n: big as i64 })
}
