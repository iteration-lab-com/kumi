pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(file) = cx.db.mine(cx.actor.id)? else { return Ok(Output { removed: false }) };
    cx.db.remove(cx.actor.id)?;
    cx.files.forget(file);
    Ok(Output { removed: true })
}
