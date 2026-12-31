pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(customer) = cx.db.customer(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let invoices = cx.db.invoices(customer.id, cx.actor.id)?;
    // Billed and owed count what was sent or paid: drafts are not billed yet and void invoices are cancelled.
    let mut billed: i64 = 0;
    let mut owed: i64 = 0;
    for inv in &invoices {
        if inv.status == "sent" || inv.status == "paid" {
            billed += inv.total;
            owed += inv.total - inv.paid;
        }
    }
    Ok(Output { customer, invoices, billed, owed })
}
