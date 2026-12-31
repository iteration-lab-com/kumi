pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The new hash first, while no transaction is open (see auth/signup).
    let new_hash = cx.password.hash(&input.new);
    let Some(stored) = cx.db.password_hash(cx.actor.id)? else { return Err(Error::Unauthorized) };
    if !cx.password.verify(&input.current, &stored) {
        return Err(Error::WrongPassword);
    }
    cx.db.set_password(&new_hash, cx.actor.id)?;
    Ok(Output { changed: true })
}
