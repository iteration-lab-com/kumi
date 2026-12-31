pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(link) = cx.db.link(&sha256_hex(&input.token), cx.now)? else { return Err(Error::InvalidLink) };
    if cx.db.use_link(cx.now, link.id)? == 0 {
        return Err(Error::InvalidLink);
    }
    let Some(user) = cx.db.user(link.user_id)? else { return Err(Error::InvalidLink) };
    // Whoever opened the link reads that mailbox: that is all a mailed link proves, and it
    // is what signs them in. (With the two-factor component: its README, "The second step".)
    cx.session.sign_in(user.id, &user.role);
    Ok(Output { user_id: user.id })
}
