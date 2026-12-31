// The address your app is served at: the mailed link starts with it.
const SITE: &str = "http://127.0.0.1:8080";
// How long the link is good for.
const DAYS: i64 = 3;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let _ = input;
    let Some(me) = cx.db.me(cx.actor.id)? else { return Err(Error::Unauthorized) };
    if me.verified_ms.is_some() {
        return Err(Error::AlreadyVerified);
    }
    let token = cx.rng.token();
    cx.db.add_token(cx.actor.id, "verify", &sha256_hex(&token), cx.now, cx.now + DAYS * 86_400_000)?;
    cx.mail.send(
        &me.email,
        "Confirm your email address",
        &format!("Hello, {}.\n\nTo confirm that this address is yours, open this link:\n{SITE}/verify?token={token}\n\nIt works once, for {DAYS} days.\n", me.name),
    );
    Ok(Output { sent: true })
}
