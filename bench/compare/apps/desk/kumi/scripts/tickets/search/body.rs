pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let lo = input.q.to_lowercase();
    let mut hi = lo.clone();
    hi.push('\u{ffff}');
    let tickets = cx.db.matches(&lo, &hi)?;
    Ok(Output { tickets })
}
