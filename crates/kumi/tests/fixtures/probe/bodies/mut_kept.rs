pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut a = vec![input.b];
    let mut b = vec![1i64];
    // References in a list: what is changed through them is changed in `a` and `b`.
    for list in [&mut a, &mut b] {
        list.push(7);
    }
    let r = &mut a;
    let s = r;
    s.push(8);
    Ok(Output { out: format!("{a:?} {b:?}"), n: a.len() as i64 })
}
