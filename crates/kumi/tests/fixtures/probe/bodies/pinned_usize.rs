pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let n = 3;
    let v = vec![input.b; 2];
    let longer = v.len() > n;
    let k = if input.b > 20 { 5 } else { 0 };
    let m = n - k;
    Ok(Output { out: format!("{longer} {m}"), n: 0 })
}
