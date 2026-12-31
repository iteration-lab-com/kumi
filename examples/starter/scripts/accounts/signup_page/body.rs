pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    Ok(Output { signed_in: cx.actor.is_some() })
}
