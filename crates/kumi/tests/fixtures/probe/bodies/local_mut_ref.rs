pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut v = vec![input.b];
    let r = &mut v;
    r.push(7);
    Ok(Output { out: format!("{:?}", v), n: v.len() as i64 })
}
