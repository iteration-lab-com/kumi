pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The new hash first, while no transaction is open (see accounts/signup).
    let password_hash = cx.password.hash(&input.password);
    let Some(link) = cx.db.link(&sha256_hex(&input.token), cx.now)? else { return Err(Error::InvalidLink) };
    cx.db.set_password(&password_hash, cx.now, link.user_id)?;
    cx.db.use_links(cx.now, link.user_id)?;
    // Whoever was signed in with the old password is signed out, on every device.
    cx.session.end_all(link.user_id);
    Ok(Output { changed: true })
}
