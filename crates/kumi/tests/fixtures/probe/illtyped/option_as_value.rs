pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let n: i64 = input.t.as_deref().map(|t| t.len() as i64);
    Ok(Output { out: input.s, n })
}
