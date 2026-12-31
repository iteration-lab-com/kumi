pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let b = Box::new(input.b);
    Ok(Output { out: input.s, n: *b })
}
