pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if invoice.status != "sent" {
        return Err(Error::NotSent);
    }
    let owed = invoice.total - cx.db.paid(invoice.id)?;
    if input.amount > owed {
        return Err(Error::Overpayment);
    }
    cx.db.insert_payment(invoice.id, input.amount, cx.now)?;
    let owed = owed - input.amount;
    let status = if owed == 0 {
        cx.db.mark_paid(invoice.id, cx.now)?;
        "paid"
    } else {
        "sent"
    };
    Ok(Output { id: invoice.id, status: status.to_string(), owed })
}
