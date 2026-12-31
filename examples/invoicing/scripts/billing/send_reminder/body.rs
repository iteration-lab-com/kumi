pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    // A sent invoice is unpaid by definition: the payment that covers the total turns it into paid.
    if invoice.status != "sent" {
        return Err(Error::NotSent);
    }
    let reminder_id = cx.db.insert_reminder(invoice.id, cx.now)?;
    cx.jobs.billing_deliver_reminder(0, reminder_id);
    Ok(Output { id: invoice.id, reminder_id })
}
