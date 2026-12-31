pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let n = cx.db.count_items(cx.actor.id)?;
    // A failure the body reads instead of passing on: a negative quantity breaks a CHECK,
    // an actor without a user row breaks a foreign key.
    let made = match cx.db.add_item(cx.actor.id, &input.s, input.b, input.t.as_deref()) {
        Ok(id) => id,
        Err(e) => return Ok(Output { out: e.to_string(), n: -1 }),
    };
    let first = cx.db.add_tag(&input.s)?;
    if input.b % 2 == 0 {
        // The second insert of the same name breaks the unique index: this failure goes to the caller.
        let second = cx.db.add_tag(&input.s)?;
        return Ok(Output { out: format!("{made} {first} {second}"), n });
    }
    Ok(Output { out: format!("{made} {first}"), n })
}
