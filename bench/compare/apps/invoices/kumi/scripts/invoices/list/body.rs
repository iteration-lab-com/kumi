pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let invoices = cx.db.invoices(cx.actor.id, input.limit.unwrap_or(20))?;
    Ok(Output { invoices })
}
