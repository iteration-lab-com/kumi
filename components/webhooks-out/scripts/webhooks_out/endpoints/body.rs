pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    Ok(Output { endpoints: cx.db.mine(cx.actor.id)? })
}
