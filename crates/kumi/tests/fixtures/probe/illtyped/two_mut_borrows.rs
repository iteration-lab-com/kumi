pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let mut s = input.s;
    let first = s.as_str();
    s.push('!');
    Ok(Output { out: format!("{first}{s}"), n: input.b })
}
