pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if invoice.status != "draft" {
        return Err(Error::NotADraft);
    }
    if cx.db.delete_line(input.line_id, invoice.id)? == 0 {
        return Err(Error::LineNotFound);
    }
    cx.db.set_total(invoice.id)?;
    let total = cx.db.total(invoice.id)?;
    Ok(Output { id: invoice.id, total })
}
