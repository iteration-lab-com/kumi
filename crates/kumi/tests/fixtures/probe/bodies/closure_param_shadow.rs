pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let x = input.b;
    let f = |x: i64| x * 2;
    let g = |y: i64| y + x;
    let x = 1000i64;
    Ok(Output { out: format!("{} {} {x}", f(3), g(3)), n: 0 })
}
