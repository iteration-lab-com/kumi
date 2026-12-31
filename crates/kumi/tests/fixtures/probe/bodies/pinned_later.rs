pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 100000;
    let b = a * a;
    let pinned: i64 = a;
    let _ = (input, pinned);
    Ok(Output { out: format!("{b}"), n: b })
}
