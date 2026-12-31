pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let challenge = input.challenge.unwrap_or_default();
    let left = if challenge.is_empty() { 0 } else { cx.db.left(&sha256_hex(&challenge), cx.now)?.unwrap_or(0) };
    Ok(Output { signed_in: cx.actor.is_some() && left == 0, challenge, left })
}
