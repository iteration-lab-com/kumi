pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let a = 1;
    let k = if input.b > 0 { 3 } else { 2 };
    let b = a << (k + 30);
    Ok(Output { out: format!("{b}"), n: b as i64 })
}
