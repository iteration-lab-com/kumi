pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let v = vec![2_000_000_000, 2_000_000_000];
    let s = v.iter().sum::<i32>();
    let _ = input;
    Ok(Output { out: format!("{s}"), n: 0 })
}
