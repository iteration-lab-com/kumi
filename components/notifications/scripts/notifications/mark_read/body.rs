pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.mine(input.id, cx.actor.id)?.is_none() {
        return Err(Error::NotFound);
    }
    cx.db.read(cx.now, input.id, cx.actor.id)?;
    Ok(Output { id: input.id })
}
