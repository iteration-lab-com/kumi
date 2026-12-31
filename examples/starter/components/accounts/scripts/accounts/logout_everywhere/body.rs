pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    // Every cookie given out for this user before now stops counting when this call commits.
    cx.session.end_all(cx.actor.id);
    cx.session.sign_out();
    Ok(Output { signed_out: true })
}
