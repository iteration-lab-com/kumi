pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut v = vec![input.b, 2, 3, 4];
    let d: Vec<i64> = v.drain(1..3).collect();
    let mut w = vec![9i64];
    w.extend(d.iter().copied());
    w.append(&mut v);
    v.extend_from_slice(&w);
    w.swap(0, 1);
    w.reverse();
    Ok(Output { out: format!("{:?} {:?} {:?}", v, d, w), n: v.len() as i64 })
}
