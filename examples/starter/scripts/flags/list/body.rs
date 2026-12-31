pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    Ok(Output { flags: cx.db.all_flags()? })
}
