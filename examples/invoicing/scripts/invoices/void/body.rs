pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if invoice.status != "draft" && invoice.status != "sent" {
        return Err(Error::AlreadyClosed);
    }
    if cx.db.payment_count(invoice.id)? > 0 {
        return Err(Error::HasPayments);
    }
    cx.db.mark_void(invoice.id)?;
    Ok(Output { id: invoice.id, status: "void".to_string() })
}
