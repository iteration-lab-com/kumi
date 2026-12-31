pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // Each of these gets its type from how the value is used later. The compiler works that
    // out; an interpreter without types cannot.
    let n = input.s.parse().unwrap_or(input.b);
    let name = input.t.clone().unwrap_or_default();
    let letters = input.s.chars().filter(|c| c.is_alphabetic()).collect();
    Ok(Output { out: letters, n: n + name.len() as i64 })
}
