pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Hash before the first query: the transaction opens at the first query, and a hash
    // takes tens of milliseconds that no other writer should have to wait for.
    let password_hash = cx.password.hash(&input.password);
    if cx.db.user_by_email(&input.email)?.is_some() {
        return Err(Error::EmailTaken);
    }
    let user_id = cx.db.insert_user(&input.email, &input.name, &password_hash)?;
    cx.session.sign_in(user_id, "user");
    Ok(Output { user_id })
}
