pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The Output's field decides: `out` is a text, so the letters are collected into a String.
    // Here the field is written with its name, behind `return`.
    let shown = input.t.clone().unwrap_or_else(|| "none".to_string()).chars().map(|c| c.to_ascii_uppercase()).collect();
    return Ok(Output { n: input.b, out: shown });
}
