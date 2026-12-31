pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    Ok(Output { items: cx.db.recent(cx.actor.id)?, unread: cx.db.unread(cx.actor.id)? })
}
