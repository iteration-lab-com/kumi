pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut v = vec![input.b, 2, 3];
    for (i, x) in v.iter_mut().enumerate() {
        *x += i as i64;
    }
    v.iter_mut().for_each(|x| *x *= 2);
    Ok(Output { out: format!("{:?}", v), n: v[2] })
}
