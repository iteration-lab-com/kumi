pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    if input.b > 1000 {
        return Err("too big".to_string());
    }
    Ok(Output { out: input.s, n: input.b })
}
