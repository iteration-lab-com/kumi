// The address your app is served at: the mailed link starts with it.
const SITE: &str = "http://127.0.0.1:8080";
// How long the link that verifies an address is good for.
const DAYS: i64 = 3;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // Hash before the first query: the transaction opens at the first query, and a hash
    // takes tens of milliseconds that no other writer should have to wait for.
    let password_hash = cx.password.hash(&input.password);
    let email = input.email.to_lowercase();
    let looks_right = email.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.')) && !email.contains(char::is_whitespace);
    if !looks_right {
        return Err(Error::Invalid("email: must be a mail address".to_string()));
    }
    if cx.db.id_of(&email)?.is_some() {
        return Err(Error::EmailTaken);
    }
    cx.db.add_user(&email, &input.name, &password_hash, cx.now)?;
    let Some(user_id) = cx.db.id_of(&email)? else { return Err(Error::Unauthorized) };
    // The link holds a token; what is stored is its hash.
    let token = cx.rng.token();
    cx.db.add_token(user_id, "verify", &sha256_hex(&token), cx.now, cx.now + DAYS * 86_400_000)?;
    cx.mail.send(
        &email,
        "Confirm your email address",
        &format!("Welcome, {}.\n\nTo confirm that this address is yours, open this link:\n{SITE}/verify?token={token}\n\nIt works once, for {DAYS} days. If you did not create an account, you can ignore this.\n", input.name),
    );
    cx.session.sign_in(user_id, "user");
    Ok(Output { user_id })
}
