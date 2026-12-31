/// The largest total an invoice may reach, in cents (10 billion in the currency).
const MAX_TOTAL: i64 = 1_000_000_000_000;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.customer(input.customer_id, cx.actor.id)?.is_none() {
        return Err(Error::CustomerNotFound);
    }
    let id = cx.db.insert_invoice(cx.actor.id, input.customer_id, input.note.as_deref(), cx.now)?;
    let mut total = 0;
    let mut lines = Vec::new();
    for line in &input.lines {
        // Both factors are capped by [types.Line], so the product fits in 64 bits.
        let amount = line.quantity * line.unit_price;
        total += amount;
        // Returning an error takes back the invoice and the lines written so far: the
        // call is one transaction.
        if total > MAX_TOTAL {
            return Err(Error::TotalTooLarge);
        }
        let line_id = cx.db.insert_line(id, &line.description, line.quantity, line.unit_price)?;
        lines.push(Billed { line_id, description: line.description.clone(), amount });
    }
    cx.db.set_total(id, total)?;
    Ok(Output { id, total, lines })
}
