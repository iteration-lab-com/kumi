pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = (input.b, input.s.clone());
    let b = (input.b, "m".to_string());
    let o = a.cmp(&b);
    let p = a.partial_cmp(&b);
    let q = input.s.as_str() < "m";
    let r = Some(input.b) < None;
    let s2 = [1i64, 2] < [1i64, 3];
    Ok(Output { out: format!("{:?} {:?} {q} {r} {s2}", o, p), n: 0 })
}
