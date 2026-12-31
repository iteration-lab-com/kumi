pub fn run(cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    cx.session.sign_out();
    Ok(Output { ok: true })
}
