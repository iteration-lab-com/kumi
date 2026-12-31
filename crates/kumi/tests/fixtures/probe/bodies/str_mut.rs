pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut s = input.s.clone();
    s.push_str("x");
    s.insert(0, 'y');
    let t = &mut s;
    t.push('z');
    s.truncate(3);
    let mut u = s.clone();
    u.make_ascii_uppercase();
    Ok(Output { out: format!("{s} {u}"), n: s.len() as i64 })
}
