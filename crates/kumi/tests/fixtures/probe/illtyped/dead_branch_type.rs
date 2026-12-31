pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    if input.b > 1000 {
        return Ok(Output { out: 5, n: 0 });
    }
    Ok(Output { out: input.s, n: input.b })
}
