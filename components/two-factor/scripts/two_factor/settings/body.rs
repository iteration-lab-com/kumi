pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let on = cx.db.mine(cx.actor.id)?.is_some();
    Ok(Output { on, recovery_left: cx.db.left(cx.actor.id)? })
}
