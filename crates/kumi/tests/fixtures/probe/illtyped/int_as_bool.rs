pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    if input.b > 1000 && input.a {
        return Err(Error::Bad);
    }
    Ok(Output { out: input.s, n: input.b })
}
