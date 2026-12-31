// Your app's name, as an authenticator app shows it next to the code. Letters, digits and hyphens.
const ISSUER: &str = "Kumi-app";

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    if cx.db.mine(cx.actor.id)?.is_some_and(|row| row.confirmed_ms.is_some()) {
        return Err(Error::AlreadyOn);
    }
    // 160 bits from the system, in the form authenticator apps take (base32).
    let random = format!("{}{}", cx.rng.token(), cx.rng.token());
    let secret = totp_secret(&random[..40]);
    cx.db.forget(cx.actor.id)?;
    cx.db.keep(cx.actor.id, &secret, cx.now)?;
    // What a phone's camera or a tap on the link hands to the app. The label says whose
    // account it is; put the user's address there if your users have one.
    let uri = format!("otpauth://totp/{ISSUER}:user-{}?secret={secret}&issuer={ISSUER}&algorithm=SHA1&digits=6&period=30", cx.actor.id);
    Ok(Output { secret, uri })
}
