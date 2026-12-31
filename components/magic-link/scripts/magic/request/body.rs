// The address your app is served at: the mailed link starts with it.
const SITE: &str = "http://127.0.0.1:8080";
// How long a link is good for.
const MINUTES: i64 = 15;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let email = input.email.to_lowercase();
    cx.db.forget(cx.now - 86_400_000)?;
    // An address without an account gets the same answer and no mail: this script does not
    // say which addresses have accounts. Nor does one that was mailed a moment ago get
    // another: nobody's mailbox is filled through this form.
    if let Some(user_id) = cx.db.id_of(&email)?
        && cx.db.recent(user_id, cx.now - 60_000)? == 0
    {
        // The link holds a token, 128 bits from the system; what is stored is its hash.
        let token = cx.rng.token();
        cx.db.end_older(cx.now, user_id)?;
        cx.db.keep(user_id, &sha256_hex(&token), cx.now, cx.now + MINUTES * 60_000)?;
        cx.mail.send(
            &email,
            "Your sign-in link",
            &format!("To sign in, open this link:\n{SITE}/login/link/open?token={token}\n\nIt works once, for {MINUTES} minutes. If you did not ask for it, ignore this: nobody is signed in by a link that was not opened.\n"),
        );
    }
    Ok(Output { sent: true })
}
