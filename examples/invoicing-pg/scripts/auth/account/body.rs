pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(account) = cx.db.account(cx.actor.id)? else { return Err(Error::Gone) };
    Ok(Output { account })
}
