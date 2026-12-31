pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = &cx;
    let mut o = Some(input.b);
    if let Some(x) = o.as_mut() {
        *x += 1;
    }
    if let Some(x) = &mut o {
        *x += 10;
    }
    Ok(Output { out: format!("{:?}", o), n: o.unwrap_or(0) })
}
