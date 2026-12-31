pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if input.amount == 0 {
        return Err(Error::ZeroAmount);
    }
    let Some(row) = cx.db.row(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let total = row.amount.saturating_add(input.amount);
    cx.db.set_amount(total, row.id)?;
    cx.db.post(row.id, input.amount, &input.note)?;
    let entries = cx.db.entries(row.id)?;
    Ok(Output { id: row.id, total, entries })
}
