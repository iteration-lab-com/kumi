pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(reminder) = cx.db.reminder(input.reminder_id)? else { return Ok(Output { delivered: false, owed: 0 }) };
    if reminder.status != "sent" {
        return Ok(Output { delivered: false, owed: 0 });
    }
    let owed = reminder.total - reminder.paid;
    if owed <= 0 {
        return Ok(Output { delivered: false, owed: 0 });
    }
    // Claim the reminder first: a second run finds it delivered and sends nothing.
    if cx.db.mark_delivered(reminder.id, cx.now)? == 0 {
        return Ok(Output { delivered: false, owed });
    }
    let subject = format!("Reminder: invoice #{} is still open", reminder.invoice_id);
    let text = format!(
        "Hello {},\n\nInvoice #{} for {} has {} still to pay.\n",
        reminder.customer_name,
        reminder.invoice_id,
        money(reminder.total),
        money(owed)
    );
    cx.mail.send(&reminder.customer_email, &subject, &text);
    Ok(Output { delivered: true, owed })
}
