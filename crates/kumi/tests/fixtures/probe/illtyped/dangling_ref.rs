fn pick(a: &str, b: &str) -> &str {
    if a.len() > b.len() { a } else { b }
}

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let out = pick(&input.s, "x").to_string();
    Ok(Output { out, n: input.b })
}
