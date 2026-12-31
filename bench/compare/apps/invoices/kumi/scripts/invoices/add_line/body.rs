pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(id) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let line_id = cx.db.insert_line(id, &input.description, input.quantity, input.unit_price)?;
    let total = cx.db.set_total(id)?;
    Ok(Output { id, line_id, total })
}
