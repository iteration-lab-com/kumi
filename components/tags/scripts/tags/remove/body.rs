pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let removed = cx.db.remove(cx.actor.id, &input.kind, input.id, &input.name.to_lowercase())? > 0;
    Ok(Output { removed })
}
