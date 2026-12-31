pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if let Some(t) = cx.db.target(input.reply_id, input.ticket_id)? {
        let recipient = if t.author_role == "agent" { t.customer_email.as_str() } else { "support@example.com" };
        cx.db.record(input.ticket_id, input.reply_id, recipient, cx.now)?;
    }
    Ok(Output {})
}
