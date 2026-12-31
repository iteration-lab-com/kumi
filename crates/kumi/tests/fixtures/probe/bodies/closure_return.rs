pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let f = |x: i64| -> i64 {
        if x > 3 {
            return 1;
        }
        2
    };
    let a = f(input.b);
    let n: i64 = (0..5i64).map(|x| { if x == 2 { return 100; } x }).sum();
    Ok(Output { out: format!("{a}"), n: n + 1000 })
}
