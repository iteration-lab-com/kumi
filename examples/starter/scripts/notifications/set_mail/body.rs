pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(email) = input.email.map(|e| e.to_lowercase()) else {
        cx.db.stop(cx.actor.id, &input.kind)?;
        return Ok(Output { mailed: false });
    };
    let looks_right = email.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.')) && !email.contains(char::is_whitespace);
    if !looks_right {
        return Err(Error::Invalid("email: must be a mail address".to_string()));
    }
    // The address is whatever the caller typed: it may be somebody else's. So it gets one
    // mail, with a code, and nothing more until the code comes back (`confirm_mail`). What
    // is stored is the code's hash.
    let code = cx.rng.token();
    let confirm_hash = sha256_hex(&code);
    match cx.db.chosen(cx.actor.id, &input.kind)? {
        Some(_) => cx.db.change(&email, &confirm_hash, cx.actor.id, &input.kind)?,
        None => cx.db.choose(cx.actor.id, &input.kind, &email, &confirm_hash)?,
    };
    cx.mail.send(
        &email,
        "Confirm this address for notifications",
        &format!("Someone asked for notifications of the kind `{}` to be mailed to this address.\n\nIf it was you, enter this code on the page you asked from:\n\n{code}\n\nIf it was not, ignore this: nothing more will be sent here.\n", input.kind),
    );
    Ok(Output { mailed: true })
}
