pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let email = input.email.to_lowercase();
    let mut parts = email.split('@');
    let valid = matches!((parts.next(), parts.next(), parts.next()), (Some(local), Some(domain), None) if !local.is_empty() && !domain.is_empty());
    if !valid {
        return Err(Error::Invalid("email: must contain exactly one @ with text on both sides".to_string()));
    }
    if cx.db.by_email(&email)?.is_some() {
        return Err(Error::Taken);
    }
    let id = cx.db.insert_account(&email, &input.name, cx.now)?;
    cx.jobs.accounts_welcome(0, id);
    Ok(Output { id })
}
