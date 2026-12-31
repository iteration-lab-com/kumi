pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The closure keeps the `k` of its block; the `k` declared afterwards is another variable.
    let f = {
        let k = 2;
        move |x: i64| x.saturating_mul(k)
    };
    let k = 100;
    let n = f(input.b) + k;
    Ok(Output { out: format!("{n}"), n })
}
