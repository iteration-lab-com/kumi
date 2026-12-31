pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(link) = cx.db.link(&sha256_hex(&input.token), cx.now)? else { return Err(Error::InvalidLink) };
    cx.db.set_verified(cx.now, link.user_id)?;
    cx.db.use_link(cx.now, link.id)?;
    Ok(Output { verified: true })
}
