pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let changed = cx.db.deactivate(cx.actor.id, input.token.trim(), cx.now)?;
    Ok(Output { removed: changed > 0 })
}
