pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if invoice.status != "draft" {
        return Err(Error::NotADraft);
    }
    if invoice.total == 0 {
        return Err(Error::EmptyInvoice);
    }
    cx.db.mark_sent(invoice.id, cx.now)?;
    cx.jobs.billing_deliver_invoice(0, invoice.id);
    Ok(Output { id: invoice.id, status: "sent".to_string() })
}
