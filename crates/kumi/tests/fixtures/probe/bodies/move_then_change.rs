pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut k = input.b;
    let f = move |x: i64| x + k;
    k = 100;
    let r = f(1);
    Ok(Output { out: format!("{r} {k}"), n: r })
}
