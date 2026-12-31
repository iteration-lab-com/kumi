pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let removed = cx.db.forget_gone()? + cx.db.forget_changed()?;
    let added = cx.db.take_in()?;
    Ok(Output { added: added as i64, removed: removed as i64 })
}
