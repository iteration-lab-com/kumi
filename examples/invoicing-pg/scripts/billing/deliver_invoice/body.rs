pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(invoice) = cx.db.invoice(input.invoice_id)? else { return Ok(Output { delivered: false }) };
    if invoice.status != "sent" {
        return Ok(Output { delivered: false });
    }
    let subject = format!("Invoice #{} from Invoicing", invoice.id);
    let text = format!("Hello {},\n\nInvoice #{} for {} is ready.\n", invoice.customer_name, invoice.id, money(invoice.total));
    cx.mail.send(&invoice.customer_email, &subject, &text);
    Ok(Output { delivered: true })
}
