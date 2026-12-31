pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let invoices = cx.db.invoices(cx.actor.id)?;
    let customers = cx.db.customers(cx.actor.id)?;
    Ok(Output { invoices, customers })
}
