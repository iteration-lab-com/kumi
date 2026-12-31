pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut v = vec![input.b, 2, 3];
    for x in v.iter_mut() {
        *x += 1;
    }
    Ok(Output { out: format!("{:?}", v), n: v[0] })
}
