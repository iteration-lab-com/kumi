fn all_up(v: &mut Vec<i64>) {
    for x in v {
        *x += 1;
    }
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut a = vec![input.b, 2];
    all_up(&mut a);
    Ok(Output { out: format!("{a:?}"), n: a[0] })
}
