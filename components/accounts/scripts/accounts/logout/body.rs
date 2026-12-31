pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    cx.session.sign_out();
    Ok(Output { signed_out: true })
}
