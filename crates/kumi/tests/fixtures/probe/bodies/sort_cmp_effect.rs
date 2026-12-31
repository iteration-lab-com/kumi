pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut calls = 0i64;
    let mut v = vec![input.a, input.b, 0];
    v.sort_by(|x, y| {
        calls += 1;
        x.cmp(y)
    });
    Ok(Output { out: format!("{v:?}"), n: calls })
}
