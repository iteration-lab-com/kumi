type Pair = (i64, i64);
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let p: Pair = (input.a, input.b);
    let _ = cx;
    Ok(Output { out: String::new(), n: p.1 })
}
