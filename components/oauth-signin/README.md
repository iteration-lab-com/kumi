# oauth-signin

Sign in with an outside account, for a Kumi app that has users: Google, GitHub, and any OpenID Connect provider. The files are yours now: this folder (`components/oauth-signin/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `oauth/start` | `POST /oauth/start` | Begins: stores a state and a PKCE verifier, answers with the provider's address to send the browser to. |
| `oauth/callback` | `GET /oauth/callback/:provider` | Where the provider sends the browser back. A page with a script, nothing else. |
| `oauth/finish_google`, `oauth/finish_github`, `oauth/finish_oidc` | `POST /oauth/finish/<provider>` | Exchanges the code, learns who it is, signs in as the user that account is tied to. One script per provider. |
| `oauth/identities` | `GET /account/sign-in` | The caller's tied accounts, the buttons that tie another. |
| `oauth/unlink` | `POST /oauth/identities/:id/remove` | Removes one of the caller's own. |

Tables (at the end of `schema.sql`): `oauth_identities` (which outside account is which user) and `oauth_states` (sign-ins that were begun). `partials/oauth_buttons.html` (the buttons) and `static/oauth_signin.js` (both ends of the flow in the browser).

It expects your `users` table to have `id`, `email`, `role` and `verified_ms` (when the address was confirmed here, NULL until then): the `accounts` component's table has them. Without `verified_ms`, `kumi add` says so; add the column, or take this folder (`--from`) and change the query `confirmed_user` to what "confirmed" is in your app.

## After adding

1. **Keep the providers you use, delete the others**: each `finish_<provider>` script names its provider's client secret, and the server does not start without the secret of every script that is there. Delete the folder, and the button in `partials/oauth_buttons.html`.
2. **Register the app with each provider** with the redirect address `<your address>/oauth/callback/<provider>`. Set the client id and public site URL via environment variables (`OAUTH_SITE`, `GOOGLE_CLIENT_ID`, `GITHUB_CLIENT_ID`, `OIDC_CLIENT_ID`) — or edit the `const` fallbacks in `scripts/oauth/start/body.rs` and `scripts/oauth/finish_<provider>/body.rs` — and set each provider's client secret in the server's environment (`GOOGLE_CLIENT_SECRET`, `GITHUB_CLIENT_SECRET`, `OIDC_CLIENT_SECRET`). Reading them through `[effects] env` lets the same release binary run across dev, preview, and production with zero source edits.
3. **For the generic provider** (`oidc`): its endpoints are in its `/.well-known/openid-configuration`. Configure `OIDC_AUTHORIZE_URL`, `OIDC_TOKEN_URL`, `OIDC_ISSUER`, and (optionally, if the provider omits `email`/`email_verified` from `id_token`) `OIDC_USERINFO_URL` in the environment (or edit the fallback constants), and put the provider's host (or `host_env`) into `http` in `finish_oidc/spec.toml` (a script reaches only the hosts its spec names; if the userinfo endpoint is on a different host, add a second `{ host = "...", bearer = true, headers = ["accept"] }` entry).
4. **Put the buttons on your sign-in page**: `{% include "oauth_buttons.html" %}`, and link to `/account/sign-in`. `static/oauth_signin.js` uses delegated click handling and listens to `kumi:nav`, so it works with `[ui] nav = true` soft navigation out of the box.

## How it works, and what each part is for

- **The authorization-code flow.** The browser is sent to the provider with a `state` and a PKCE `code_challenge`; the provider sends it back with a `code`; this server exchanges the code at the provider's token endpoint, with the `code_verifier` only it has and the client secret only it holds. No token ever passes through the browser.
- **`state`** is 128 bits from the system, stored as its SHA-256, good once, for ten minutes, for one provider. A callback with a state this server did not give out asks the provider nothing.
- **PKCE** (`S256`): the verifier is 256 bits, stays in `oauth_states`, and only its hash goes out. A code that leaks on its way back is of no use without it.
- **The browser that began is the browser that finishes.** `static/oauth_signin.js` makes a random value, keeps it in the tab's session storage, and sends it at both ends; the server stores its hash with the state and compares. Without it, someone could begin a sign-in with their own account and have another person's browser finish it (the visitor would be signed in as the attacker). Kumi has no cookie for a visitor who is not signed in, which is why this value is the browser's own; it is also why the flow needs JavaScript.
- **Who it is, is read from the token endpoint's answer and from nowhere else.** For Google and the generic provider that is the identity token's claims (`sub`, `email`, `email_verified`), read with `jwt_claims_unverified`: its signature is not checked and need not be, because the token came over TLS from the provider's own token endpoint in the answer to a request this server made. That is the one place such a token may be read this way; never read one that came from a browser. `aud` (string or array) must include your client id, `azp` (if present) must equal it, `iss` must match the provider (ignoring trailing `/`), and `exp` must be in the future. If `OIDC_USERINFO_URL` is configured and `id_token` omits `email` or `email_verified`, `finish_oidc` falls back to `GET $OIDC_USERINFO_URL` with the `access_token` (`bearer = true`) and verifies `sub` matches. GitHub has no identity token: its API is asked, with the access token sent back to `api.github.com` (`bearer = true` in the spec) and kept nowhere.
- **An outside account is tied to a user by an address both sides confirmed**, the first time: the provider says the address is confirmed there (`email_verified`; for GitHub the primary address, verified), and it is confirmed here (`verified_ms IS NOT NULL`). So an account someone made here with an address that is not theirs is never handed to the address's owner, and never opened by them. Afterwards the provider's own id for the account (`subject`) is what counts, whatever its address becomes.
- **Nobody is signed up here.** A person without an account gets `no_account`. Making accounts needs your users table's columns: see below.
- **A signed-in user can tie another account to themselves** on `/account/sign-in`, whatever its address; the sign-in they began can only be finished by them.

## Letting new people in

To make an account for someone who signs in for the first time, add to each finish script a query that inserts into your users table, and call it where `confirmed_user` finds nobody (only when `verified` is true). With the `accounts` component's table:

```toml
[query.new_user]
sql = "INSERT INTO users (email, name, password_hash, verified_ms, created_ms) VALUES (:email, :name, '', :now, :now)"
args = { email = "text", name = "text", now = "int" }
returns = "exec"
```

Add `"users"` to `write`. An account with `''` as its hash cannot sign in with a password until it sets one by the reset link.

## With a second step at sign-in

If the app has the `two-factor` component, a finish script must not sign someone in who has it turned on: where the body says `cx.session.sign_in(user.id, &user.role)`, do what that component's README says ("The second step").

## What is safe to change

- The buttons and every text; where the browser goes afterwards (`data-oauth-next` in `callback/view.html`); the scopes in `start/body.rs`; how long a begun sign-in lasts (`MINUTES`).
- Removing a provider (its finish script, its button, its line in `start/body.rs`).
- A second generic provider: copy `finish_oidc` under another name and route, add its name to `provider` in `start` and `callback`.

Keep: the state's hash and single use, the verifier on the server, the browser's value at both ends, claims only from the token endpoint's answer, `aud`/`iss`/`exp`, the tie by an address confirmed on both sides, and the examples that prove each.
