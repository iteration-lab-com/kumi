pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let (a, b) = (input.a, input.b);
    // Overflows at the edges of `a`, divides by zero when `b` is 0.
    let sum = a + b;
    let prod = sum * 3;
    let q = prod / b;
    let r = prod % b;
    let out = format!("{sum} {prod} {q} {r} {}", -a);
    Ok(Output { out, n: q - r })
}
