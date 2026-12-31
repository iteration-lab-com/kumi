// Defaults for local dev and tests. Override per environment without editing code using
// OAUTH_SITE, OIDC_CLIENT_ID, OIDC_ISSUER, OIDC_TOKEN_URL, and (optionally) OIDC_USERINFO_URL.
const SITE: &str = "http://127.0.0.1:8080";
// What the provider calls this app, as in scripts/oauth/start/body.rs.
const CLIENT_ID: &str = "replace-me-oidc";
// The provider's endpoints and issuer, from its /.well-known/openid-configuration.
// The endpoint host is the one this script's spec declares (literal `host` or `host_env`).
// Leave USERINFO empty unless the provider omits `email`/`email_verified` from `id_token`.
const ISSUER: &str = "https://id.example.com";
const TOKEN: &str = "https://id.example.com/token";
const USERINFO: &str = "";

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
    let client_id = cx.env.get("OIDC_CLIENT_ID").unwrap_or(CLIENT_ID);
    let issuer = cx.env.get("OIDC_ISSUER").unwrap_or(ISSUER).trim_end_matches('/');
    let token_url = cx.env.get("OIDC_TOKEN_URL").unwrap_or(TOKEN);
    let userinfo_url = cx.env.get("OIDC_USERINFO_URL").unwrap_or(USERINFO).trim();
    let redirect = format!("{site}/oauth/callback/oidc");
    // The code is exchanged for tokens by this server, with the verifier only it has and the
    // client secret the server holds (sent as a form field: `field` in the spec).
    let answer = cx.http.header("accept", "application/json").post_form(
        token_url,
        &[("grant_type", "authorization_code"), ("code", &input.code), ("redirect_uri", &redirect), ("client_id", client_id), ("code_verifier", &begun.verifier)],
    );
    if answer.status == 0 {
        return Err(Error::ProviderUnavailable);
    }
    // Who this is, is read from the identity token in THIS answer and from nowhere else. Its
    // signature is not checked and need not be: the token did not pass through a browser, it
    // came from the provider's token endpoint over TLS, in the answer to a request this server
    // made. A token from any other place (a form field, a header, a page's script) must
    // never be read this way.
    let claims = jwt_claims_unverified(&answer.text("id_token").filter(|_| answer.ok()).unwrap_or_default());
    // RFC 7519 / OIDC Core 1.0 §3.1.3.7: `aud` may be a single string or a JSON array of strings,
    // `azp` (when present) must match this client, and `iss` may carry or omit a trailing slash.
    let aud_matches = match claims.json("aud") {
        Some(aud) if aud.as_str() == Some(client_id) => true,
        Some(aud) => aud.items().iter().any(|item| item.as_str() == Some(client_id)),
        None => false,
    };
    let azp_ok = claims.text("azp").is_none_or(|azp| azp == client_id);
    let iss_matches = claims.text("iss").is_some_and(|iss| iss.trim_end_matches('/') == issuer);
    let for_this_app = aud_matches && azp_ok && iss_matches;
    let in_time = claims.int("exp").is_some_and(|exp| exp > cx.now / 1000);
    let Some(subject) = claims.text("sub").filter(|s| for_this_app && in_time && !s.is_empty() && s.len() <= 255) else {
        return Err(Error::ProviderRefused);
    };
    let mut email = claims.text("email").unwrap_or_default().to_lowercase();
    let mut verified = claims.flag("email_verified").unwrap_or(false);
    // Some OIDC providers omit `email` or `email_verified` from `id_token` and expose them on
    // the UserInfo endpoint instead. Ask UserInfo (before any write) when configured and needed.
    if (!verified || email.is_empty()) && !userinfo_url.is_empty() {
        let access_token = answer.text("access_token").unwrap_or_default();
        if !access_token.is_empty() {
            let info = cx.http.bearer(&access_token).header("accept", "application/json").get(userinfo_url);
            if info.status == 0 {
                return Err(Error::ProviderUnavailable);
            }
            if info.ok() && info.text("sub").is_none_or(|s| s == subject) {
                let info_email = info.text("email").unwrap_or_default().to_lowercase();
                let info_verified = info.flag("email_verified").unwrap_or(false);
                if !info_email.is_empty() && (email.is_empty() || (!verified && info_verified)) {
                    email = info_email;
                    verified = info_verified;
                }
            }
        }
    }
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
