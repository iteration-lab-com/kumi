// Defaults for local dev and tests; override via OAUTH_SITE and GOOGLE_CLIENT_ID.
const SITE: &str = "http://127.0.0.1:8080";
// What Google calls this app, as in scripts/oauth/start/body.rs.
const CLIENT_ID: &str = "replace-me.apps.googleusercontent.com";
// Google's token endpoint. Its host is the one this script's spec declares.
const TOKEN: &str = "https://oauth2.googleapis.com/token";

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
    let client_id = cx.env.get("GOOGLE_CLIENT_ID").unwrap_or(CLIENT_ID);
    let redirect = format!("{site}/oauth/callback/google");
    // The code is exchanged for tokens by this server, with the verifier only it has and the
    // client secret the server holds (sent as a form field: `field` in the spec).
    let answer = cx.http.header("accept", "application/json").post_form(
        TOKEN,
        &[("grant_type", "authorization_code"), ("code", &input.code), ("redirect_uri", &redirect), ("client_id", client_id), ("code_verifier", &begun.verifier)],
    );
    if answer.status == 0 {
        return Err(Error::ProviderUnavailable);
    }
    // Who this is, is read from the identity token in THIS answer and from nowhere else. Its
    // signature is not checked and need not be: the token did not pass through a browser, it
    // came from Google's token endpoint over TLS, in the answer to a request this server
    // made. A token from any other place (a form field, a header, a page's script) must
    // never be read this way.
    let claims = jwt_claims_unverified(&answer.text("id_token").filter(|_| answer.ok()).unwrap_or_default());
    let for_this_app = claims.text("aud").as_deref() == Some(client_id) && matches!(claims.text("iss").as_deref(), Some("https://accounts.google.com" | "accounts.google.com"));
    let in_time = claims.int("exp").is_some_and(|exp| exp > cx.now / 1000);
    let Some(subject) = claims.text("sub").filter(|s| for_this_app && in_time && !s.is_empty() && s.len() <= 255) else {
        return Err(Error::ProviderRefused);
    };
    let email = claims.text("email").unwrap_or_default().to_lowercase();
    let verified = claims.flag("email_verified").unwrap_or(false);
    sign_in(cx, begun.id, begun.user_id, &subject, &email, verified)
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
