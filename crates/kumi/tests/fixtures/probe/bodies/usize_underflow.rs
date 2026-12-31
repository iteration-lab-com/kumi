pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let len = input.s.len();
    // A length is unsigned: this panics for text shorter than three bytes.
    let tail = len - 3;
    let chars = input.s.chars().count();
    let diff = len - chars;
    Ok(Output { out: format!("{tail} {diff}"), n: tail as i64 })
}
