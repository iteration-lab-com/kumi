pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output {
        signed_in: cx.actor.is_some(),
    })
}
