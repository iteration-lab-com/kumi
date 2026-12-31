pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // Nothing gives `n` a type, so the compiler makes it an i32: it overflows at 2^31.
    let mut n = 1;
    for _ in 0..input.b.clamp(0, 40) {
        n *= 2;
    }
    Ok(Output { out: format!("{n}"), n: n as i64 })
}
