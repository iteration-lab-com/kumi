// Defaults for local dev and tests. Override per environment without editing code using
// OAUTH_SITE, GOOGLE_CLIENT_ID, GITHUB_CLIENT_ID, OIDC_CLIENT_ID, and OIDC_AUTHORIZE_URL.
const SITE: &str = "http://127.0.0.1:8080";
// What each provider calls this app (a client id is public; the secret is in the server's
// environment and named in the finish scripts' specs).
const GOOGLE_CLIENT_ID: &str = "replace-me.apps.googleusercontent.com";
const GITHUB_CLIENT_ID: &str = "replace-me-github";
const OIDC_CLIENT_ID: &str = "replace-me-oidc";
// The generic provider's authorization endpoint (from its /.well-known/openid-configuration).
const OIDC_AUTHORIZE: &str = "https://id.example.com/authorize";
// How long someone has to come back from the provider.
const MINUTES: i64 = 10;

pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let site = cx.env.get("OAUTH_SITE").unwrap_or(SITE).trim_end_matches('/');
    let (authorize, client_id, scope) = match input.provider.as_str() {
        "google" => ("https://accounts.google.com/o/oauth2/v2/auth", cx.env.get("GOOGLE_CLIENT_ID").unwrap_or(GOOGLE_CLIENT_ID), "openid%20email"),
        "github" => ("https://github.com/login/oauth/authorize", cx.env.get("GITHUB_CLIENT_ID").unwrap_or(GITHUB_CLIENT_ID), "read:user%20user:email"),
        _ => (cx.env.get("OIDC_AUTHORIZE_URL").unwrap_or(OIDC_AUTHORIZE), cx.env.get("OIDC_CLIENT_ID").unwrap_or(OIDC_CLIENT_ID), "openid%20email"),
    };
    // Two secrets of this sign-in, each 128 bits from the system. The state goes through
    // the browser and comes back; the verifier stays here, and only its hash goes out
    // (PKCE, S256): a code that leaks on the way back is of no use without it.
    let state = cx.rng.token();
    let verifier = format!("{}{}", cx.rng.token(), cx.rng.token());
    let challenge = sha256_base64url(&verifier);
    // A signed-in caller begins to tie another account to themselves.
    let user_id = cx.actor.as_ref().map(|a| a.id);
    cx.db.forget(cx.now)?;
    cx.db.begin(&input.provider, &sha256_hex(&state), &verifier, &sha256_hex(&input.browser), user_id, cx.now, cx.now + MINUTES * 60_000)?;
    // Every value below is hex, base64url or a configured setting of yours: nothing needs
    // encoding, as long as OAUTH_SITE holds no `&`, `#` or `?`.
    let url = format!(
        "{authorize}?response_type=code&client_id={client_id}&redirect_uri={site}/oauth/callback/{}&scope={scope}&state={state}&code_challenge={challenge}&code_challenge_method=S256",
        input.provider
    );
    Ok(Output { url })
}
