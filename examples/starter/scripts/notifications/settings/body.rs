pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    Ok(Output { kinds: cx.db.kinds(cx.actor.id)? })
}
