// The address your app is served at: the link in the mail starts with it.
const SITE: &str = "http://127.0.0.1:8080";
// How long an invitation is good for.
const DAYS: i64 = 7;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(me) = cx.db.me(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if me.role == "member" {
        return Err(Error::Forbidden);
    }
    let Some(team) = cx.db.team(input.id)? else { return Err(Error::NotFound) };
    let email = input.email.to_lowercase();
    let looks_right = email.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.')) && !email.contains(char::is_whitespace);
    if !looks_right {
        return Err(Error::Invalid("email: must be a mail address".to_string()));
    }
    if cx.db.open_for(input.id, &email, cx.now)?.is_some() {
        return Err(Error::AlreadyInvited);
    }
    // The link holds a token; what is stored is its hash. Whoever has the link may join once.
    let token = cx.rng.token();
    let role = input.role.unwrap_or_else(|| "member".to_string());
    cx.db.add(input.id, &email, &role, &sha256_hex(&token), cx.actor.id, cx.now, cx.now + DAYS * 86_400_000)?;
    cx.mail.send(
        &email,
        &format!("You are invited to join {}", team.name),
        &format!("You were invited to join the team \"{}\" as {role}.\n\nTo join, open this link and sign in:\n{SITE}/join-team?token={token}\n\nThe link works once, for {DAYS} days. If you did not expect this, you can ignore it.\n", team.name),
    );
    Ok(Output { id: input.id })
}
