pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let v = Vec::new();
    v.push(input.b);
    Ok(Output { out: format!("{v:?}"), n: input.b })
}
