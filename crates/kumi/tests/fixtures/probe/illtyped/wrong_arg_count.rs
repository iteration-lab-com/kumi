pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let id = cx.db.add_log(&input.s)?;
    Ok(Output { out: input.s, n: id })
}
