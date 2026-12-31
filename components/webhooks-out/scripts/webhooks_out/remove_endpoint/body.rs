pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    if cx.db.remove(cx.now, input.id, cx.actor.id)? == 0 {
        return Err(Error::NotFound);
    }
    cx.db.give_up(cx.now, input.id)?;
    Ok(Output { id: input.id })
}
