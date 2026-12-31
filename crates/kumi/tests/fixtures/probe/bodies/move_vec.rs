pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let v = vec![input.b, 2];
    let w = v.clone();
    let f = move || v.len() as i64 + v[0];
    let r = f();
    Ok(Output { out: format!("{r} {:?}", w), n: r })
}
