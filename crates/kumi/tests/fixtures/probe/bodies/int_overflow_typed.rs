pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let first = input.s.bytes().next().unwrap_or(1);
    // A `u8` by its use: this overflows for most texts, in both engines.
    let mut sum = 150;
    sum += first;
    Ok(Output { out: format!("{sum}"), n: 0 })
}
