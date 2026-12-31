/// The largest total an invoice may reach, in cents (10 billion in the currency).
const MAX_TOTAL: i64 = 1_000_000_000_000;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if invoice.status != "draft" {
        return Err(Error::NotADraft);
    }
    // Both factors are capped by [input], so the product fits in 64 bits.
    let amount = input.quantity * input.unit_price;
    if invoice.total + amount > MAX_TOTAL {
        return Err(Error::TotalTooLarge);
    }
    let line_id = cx.db.insert_line(invoice.id, &input.description, input.quantity, input.unit_price)?;
    cx.db.set_total(invoice.id)?;
    let total = cx.db.total(invoice.id)?;
    Ok(Output { id: invoice.id, line_id, total })
}
