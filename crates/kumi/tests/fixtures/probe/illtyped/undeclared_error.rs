pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    if input.b == 7 {
        return Err(Error::Nope);
    }
    Ok(Output { out: input.s, n: input.b })
}
