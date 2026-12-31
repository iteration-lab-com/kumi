pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let n: i64 = input.s.len();
    Ok(Output { out: format!("{n}"), n: input.b })
}
