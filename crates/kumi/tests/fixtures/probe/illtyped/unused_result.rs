pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    cx.db.add_log(&input.s, 1);
    Ok(Output { out: input.s, n: input.b })
}
