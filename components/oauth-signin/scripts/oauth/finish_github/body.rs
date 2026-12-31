// Defaults for local dev and tests; override via OAUTH_SITE and GITHUB_CLIENT_ID.
const SITE: &str = "http://127.0.0.1:8080";
// What GitHub calls this app, as in scripts/oauth/start/body.rs.
const CLIENT_ID: &str = "replace-me-github";

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    // The state is what ties this request to a sign-in this server began, and the browser's
    // value is what ties it to the browser that began it: someone who was sent a link with
    // another person's state and code cannot finish that person's sign-in as themselves,
    // and a page on another site cannot finish its own in a visitor's browser.
    let Some(begun) = cx.db.begun(&sha256_hex(&input.state), cx.now)? else { return Err(Error::InvalidState) };
    if begun.browser_hash != sha256_hex(&input.browser) {
        return Err(Error::InvalidState);
    }
    let site = cx.env.get("OAUTH_SITE").unwrap_or(SITE).trim_end_matches('/');
    let client_id = cx.env.get("GITHUB_CLIENT_ID").unwrap_or(CLIENT_ID);
    let redirect = format!("{site}/oauth/callback/github");
    // The code is exchanged for an access token by this server, with the verifier only it
    // has and the client secret the server holds (sent as a form field: `field` in the spec).
    let answer = cx.http.header("accept", "application/json").post_form(
        "https://github.com/login/oauth/access_token",
        &[("code", &input.code), ("redirect_uri", &redirect), ("client_id", client_id), ("code_verifier", &begun.verifier)],
    );
    if answer.status == 0 {
        return Err(Error::ProviderUnavailable);
    }
    // GitHub answers 200 also when it refuses, with `error` in place of the token.
    let Some(token) = answer.text("access_token").filter(|t| answer.ok() && !t.is_empty()) else { return Err(Error::ProviderRefused) };
    // GitHub has no identity token: who the access token belongs to is asked of its API,
    // with the token sent back to the host that gave it out (`bearer = true` in the spec)
    // and to no other. The token is used for these two requests and kept nowhere.
    let who = cx.http.bearer(&token).header("accept", "application/vnd.github+json").get("https://api.github.com/user");
    let Some(id) = who.int("id").filter(|id| who.ok() && *id > 0) else { return Err(Error::ProviderRefused) };
    let addresses = cx.http.bearer(&token).header("accept", "application/vnd.github+json").get("https://api.github.com/user/emails");
    // The primary address, and whether GitHub has confirmed it. An address that is confirmed
    // but not primary does not count: it is the primary one people recognise as theirs.
    let (mut email, mut verified) = (String::new(), false);
    for at in 0..20 {
        let Some(address) = addresses.text(&format!("{at}.email")) else { break };
        if addresses.ok() && addresses.flag(&format!("{at}.primary")) == Some(true) {
            email = address.to_lowercase();
            verified = addresses.flag(&format!("{at}.verified")) == Some(true);
            break;
        }
    }
    sign_in(cx, begun.id, begun.user_id, &id.to_string(), &email, verified)
}

/// Who the provider says this is, tied to a user here and signed in.
fn sign_in(cx: &mut Cx, begun_id: i64, linking: Option<i64>, subject: &str, email: &str, verified: bool) -> Result<Output, Error> {
    // Everything from here on writes: the requests to the provider came first.
    cx.db.used(cx.now, begun_id)?;
    let known = cx.db.identity(subject)?;
    let user_id = match (known, linking) {
        // A signed-in user began this to tie the account to themselves: it must still be
        // them, and the account must not be someone else's already.
        (known, Some(owner)) => {
            if cx.actor.as_ref().map(|a| a.id) != Some(owner) {
                return Err(Error::InvalidState);
            }
            match known {
                Some(other) if other != owner => return Err(Error::AlreadyLinked),
                Some(_) => {}
                None => {
                    cx.db.tie(owner, subject, email, cx.now)?;
                }
            }
            owner
        }
        // An account that was tied before: the provider's id for it is what counts.
        (Some(user_id), None) => user_id,
        // The first time: by an address both sides have confirmed, and by nothing else.
        (None, None) => {
            if !verified || email.is_empty() {
                return Err(Error::EmailNotVerified);
            }
            let Some(user) = cx.db.confirmed_user(email)? else { return Err(Error::NoAccount) };
            cx.db.tie(user.id, subject, email, cx.now)?;
            user.id
        }
    };
    let Some(user) = cx.db.user(user_id)? else { return Err(Error::NoAccount) };
    cx.session.sign_in(user.id, &user.role);
    Ok(Output { user_id: user.id })
}
