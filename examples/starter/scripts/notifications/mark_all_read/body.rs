pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let marked = cx.db.read_all(cx.now, cx.actor.id)?;
    Ok(Output { marked: marked as i64 })
}
