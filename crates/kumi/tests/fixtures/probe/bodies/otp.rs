// One-time codes and the hash a sign-in with an outside account sends ahead: the same secret,
// time and text give the same answer in both engines.
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let secret = totp_secret("3132333435363738393031323334353637383930");
    let code = totp(&secret, cx.now + (input.a % 1000) * 30_000);
    if code.len() != 6 || totp("not a secret", cx.now) != "" {
        return Err(Error::Bad);
    }
    Ok(Output { out: format!("{secret} {code} {}", sha256_base64url(&input.s)), n: code.len() as i64 })
}
