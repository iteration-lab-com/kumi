pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let x = input.s + 1;
    Ok(Output { out: x, n: input.b })
}
