pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut o = Some(input.b);
    let t = o.take();
    let mut p = Some(1i64);
    let old = p.replace(input.b);
    let q = p.get_or_insert(5);
    *q += 1;
    Ok(Output { out: format!("{:?} {:?} {:?} {:?}", o, t, p, old), n: 0 })
}
