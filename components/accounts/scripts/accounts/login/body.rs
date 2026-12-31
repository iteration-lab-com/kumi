pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(user) = cx.db.by_email(&input.email.to_lowercase())? else {
        // No such account. Do the work of checking a password anyway, so that this answer
        // takes as long as "wrong password" and the clock does not say which addresses exist.
        let _ = cx.password.verify_absent(&input.password);
        return Err(Error::WrongLogin);
    };
    if !cx.password.verify(&input.password, &user.password_hash) {
        return Err(Error::WrongLogin);
    }
    cx.session.sign_in(user.id, &user.role);
    Ok(Output { user_id: user.id })
}
