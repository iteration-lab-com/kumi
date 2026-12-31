pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut o = Some(input.b);
    match &mut o {
        Some(v) => *v += 1,
        None => {}
    }
    let mut pair = (input.b, 2i64);
    let (a, b) = &mut pair;
    *a += 1;
    *b += 1;
    let mut v = vec![(1i64, 2i64)];
    for (x, y) in &mut v {
        *x += *y;
    }
    Ok(Output { out: format!("{:?} {:?} {:?}", o, pair, v), n: 0 })
}
