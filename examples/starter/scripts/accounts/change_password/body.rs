pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The new hash first, while no transaction is open (see accounts/signup).
    let new_hash = cx.password.hash(&input.new);
    let Some(user) = cx.db.stored(cx.actor.id)? else { return Err(Error::Unauthorized) };
    if !cx.password.verify(&input.current, &user.password_hash) {
        return Err(Error::WrongPassword);
    }
    cx.db.set_password(&new_hash, cx.actor.id)?;
    // A reset link that was mailed while the old password stood would set a third one.
    cx.db.void_links(cx.now, cx.actor.id)?;
    // Whoever knew the old password is signed out; the caller, who knows the new one, stays.
    cx.session.end_all(cx.actor.id);
    cx.session.sign_in(cx.actor.id, &user.role);
    Ok(Output { changed: true })
}
