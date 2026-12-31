pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(account) = cx.db.account(input.account_id)? else { return Ok(Output { sent: false }) };
    let subject = format!("Welcome, {}", account.name);
    let text = format!("Hello {}, your account {} is ready.", account.name, account.id);
    cx.mail.send(&account.email, &subject, &text);
    cx.db.mark_welcomed(account.id)?;
    Ok(Output { sent: true })
}
