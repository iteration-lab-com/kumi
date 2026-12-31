pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let a = input.s;
    let b = input.s;
    Ok(Output { out: format!("{a}{b}"), n: input.b })
}
