fn apply(f: impl Fn(i64) -> i64, x: i64) -> i64 {
    f(f(x))
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // A closure that uses a local, called from inside another function.
    let n = apply(|x| x + input.b, 1);
    Ok(Output { out: format!("{n}"), n })
}
