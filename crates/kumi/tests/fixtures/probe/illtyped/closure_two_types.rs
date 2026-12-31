pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let show = |x| format!("{x}");
    let out = show(input.b) + &show(input.s.as_str());
    Ok(Output { out, n: input.b })
}
