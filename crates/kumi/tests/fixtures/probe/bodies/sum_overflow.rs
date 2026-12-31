pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let v = vec![input.a, input.a];
    let s: i64 = v.iter().sum();
    let p: i64 = v.iter().product();
    Ok(Output { out: format!("{s}"), n: p })
}
