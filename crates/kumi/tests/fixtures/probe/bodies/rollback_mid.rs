pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let me = cx.actor.id;
    let before = cx.db.count_items(me)?;
    let id = cx.db.add_item(me, &input.s, input.b.rem_euclid(50), input.t.as_deref())?;
    cx.db.add_log("added", id)?;
    if input.b % 3 == 0 {
        return Err(Error::Bad);
    }
    let mut total = 0i64;
    for item in cx.db.items(me)? {
        if item.qty > 40 {
            cx.db.set_qty(item.qty - 41, item.id)?;
        }
        total += item.qty;
    }
    Ok(Output { out: format!("{before}"), n: total })
}
