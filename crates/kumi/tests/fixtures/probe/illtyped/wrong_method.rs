pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let n = input.b.len();
    Ok(Output { out: input.s, n: n as i64 })
}
