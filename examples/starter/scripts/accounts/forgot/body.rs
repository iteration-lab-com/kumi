// The address your app is served at: the mailed link starts with it.
const SITE: &str = "http://127.0.0.1:8080";
// How long a reset link is good for.
const MINUTES: i64 = 60;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let email = input.email.to_lowercase();
    // An address without an account gets the same answer and no mail: this script does not
    // say which addresses have accounts.
    if let Some(user_id) = cx.db.id_of(&email)? {
        let token = cx.rng.token();
        cx.db.add_token(user_id, "reset", &sha256_hex(&token), cx.now, cx.now + MINUTES * 60_000)?;
        cx.mail.send(
            &email,
            "Reset your password",
            &format!("Someone asked to reset the password of your account.\n\nTo choose a new one, open this link:\n{SITE}/reset?token={token}\n\nIt works once, for {MINUTES} minutes. If it was not you, ignore this: your password stays as it is.\n"),
        );
    }
    Ok(Output { sent: true })
}
