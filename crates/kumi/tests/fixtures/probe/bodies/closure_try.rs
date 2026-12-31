pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.items(cx.actor.id)?;
    // `?` inside the closure: the closure's own error type decides what it converts to.
    let done: Result<Vec<i64>, Error> = rows
        .iter()
        .map(|r| {
            let n = cx.db.set_qty(r.qty + input.b - 3, r.id)?;
            Ok(n)
        })
        .collect();
    let done = done?;
    Ok(Output { out: format!("{done:?}"), n: done.len() as i64 })
}
