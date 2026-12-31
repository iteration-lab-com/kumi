pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    Ok(Output { sent: input.sent.unwrap_or(false) })
}
