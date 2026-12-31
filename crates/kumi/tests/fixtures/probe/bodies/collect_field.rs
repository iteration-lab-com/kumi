pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    // The Output's field decides, written short: the variable has the field's name.
    let out = input.s.split('.').map(|part| part.trim()).filter(|part| !part.is_empty()).collect();
    Ok(Output { out, n: input.a })
}
