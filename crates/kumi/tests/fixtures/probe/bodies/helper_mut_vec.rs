fn bump(v: &mut Vec<i64>) {
    v.push(1);
}
fn inc(n: &mut i64) {
    *n += 1;
}
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut v = vec![input.b];
    bump(&mut v);
    let mut n = 0i64;
    inc(&mut n);
    Ok(Output { out: format!("{:?}", v), n })
}
