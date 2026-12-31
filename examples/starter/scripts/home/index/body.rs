pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    // The role is the one the session was given at sign-in.
    let admin = cx.actor.as_ref().is_some_and(|a| a.role == "admin");
    Ok(Output { signed_in: cx.actor.is_some(), admin })
}
