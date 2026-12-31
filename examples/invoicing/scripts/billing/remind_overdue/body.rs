const DAY_MS: i64 = 86_400_000;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let overdue = cx.db.overdue(cx.now - 14 * DAY_MS, cx.now - 7 * DAY_MS)?;
    let mut queued = 0;
    for invoice in overdue {
        // The same row and job the "Send reminder" button creates.
        let reminder_id = cx.db.insert_reminder(invoice.id, cx.now)?;
        cx.jobs.billing_deliver_reminder(0, reminder_id);
        queued += 1;
    }
    Ok(Output { queued })
}
