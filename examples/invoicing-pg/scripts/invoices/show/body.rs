pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    let lines = cx.db.lines(input.id)?;
    let payments = cx.db.payments(input.id)?;
    let reminders = cx.db.reminders(input.id)?;
    let attachments = cx.db.attachments(input.id)?;
    let paid: i64 = payments.iter().map(|p| p.amount).sum();
    let owed = invoice.total - paid;
    let is_draft = invoice.status == "draft";
    let is_sent = invoice.status == "sent";
    let can_void = (is_draft || is_sent) && payments.is_empty();
    Ok(Output { invoice, lines, payments, reminders, attachments, paid, owed, is_draft, is_sent, can_void })
}
