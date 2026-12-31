pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let mut ids = Vec::new();
    for i in 0..input.b.clamp(0, 4) {
        let id = cx.db.add_log(&format!("{}-{i}", input.s), i)?;
        ids.push(id);
    }
    let rows = cx.db.items(cx.actor.id)?;
    // Each update runs inside the closure; the first failure stops the rest.
    let updated: Result<Vec<i64>, DbError> = rows.iter().map(|r| cx.db.set_qty(r.qty + input.b - 3, r.id)).collect();
    let updated = updated?;
    let changed: i64 = updated.iter().sum();
    let total = cx.db.sum_qty(cx.actor.id)?;
    Ok(Output { out: format!("{ids:?} {changed}"), n: total })
}
