pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = cx;
    let v = vec![input.b];
    Ok(Output { out: format!("{:#?}", v), n: 0 })
}
