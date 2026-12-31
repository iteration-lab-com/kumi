pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.mine(input.id, cx.actor.id)?.is_none() {
        return Err(Error::NotFound);
    }
    // A key that is already revoked stays revoked since the first time.
    cx.db.revoke(cx.now, input.id)?;
    Ok(Output { id: input.id })
}
