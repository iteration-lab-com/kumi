pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let _ = input.b;
    Ok(Output { out: input.s })
}
