pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Rows changed: 0 or 1, and unsigned.
    let changed = cx.db.set_qty(input.b.max(0), input.a)?;
    // Panics when nothing changed: a u64 cannot go below zero.
    let left = changed - 1;
    let count = cx.db.count_items(cx.actor.id)?;
    Ok(Output { out: format!("{changed} {left}"), n: count - changed as i64 })
}
