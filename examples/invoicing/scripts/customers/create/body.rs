pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if !looks_like_email(&input.email) {
        return Err(Error::BadEmail);
    }
    // A session can outlive its user row; the insert below needs the owner to exist.
    if cx.db.user(cx.actor.id)?.is_none() {
        return Err(Error::Unauthorized);
    }
    let id = cx.db.insert_customer(cx.actor.id, &input.name, &input.email, cx.now)?;
    Ok(Output { id })
}

/// One at sign with text on both sides and no white space. Delivery is the real test.
fn looks_like_email(email: &str) -> bool {
    if email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else { return false };
    !local.is_empty() && !domain.is_empty() && !domain.contains('@')
}
