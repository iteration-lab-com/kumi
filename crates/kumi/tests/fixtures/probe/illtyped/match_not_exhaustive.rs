pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let n = match input.b > 100 {
        false => 1,
    };
    Ok(Output { out: input.s, n })
}
