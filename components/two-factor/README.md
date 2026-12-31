# two-factor

A second step at sign-in for a Kumi app: a six-digit code from an authenticator app (TOTP, RFC 6238), with recovery codes for when the phone is gone. The files are yours now: this folder (`components/two-factor/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `two_factor/settings` | `GET /account/two-factor` | Whether the caller has it on, how many recovery codes are left, the buttons. |
| `two_factor/begin` | `POST /account/two-factor/begin` | Makes a secret for the caller's authenticator app and answers with it, once. Nothing is on yet. |
| `two_factor/confirm` | `POST /account/two-factor/confirm` | Takes the first code from the app, turns the step on, answers with eight recovery codes, once. |
| `two_factor/disable` | `POST /account/two-factor/disable` | Turns it off, given a code from the app or a recovery code. |
| `two_factor/second_page` | `GET /login/second` | Where a sign-in goes after its first step: the form for the code, or the way on. |
| `two_factor/verify` | `POST /login/second` | The second step: a right code signs in; a wrong one is counted, and five end that sign-in. |

Tables (at the end of `schema.sql`): `two_factor` (who has it, their secret, the last step a code was taken for), `two_factor_recovery` (recovery codes, as hashes), `two_factor_challenges` (sign-ins that owe their second step). `static/two_factor.js` shows the secret and the recovery codes from the answers that hold them.

## The second step

**This is the step that turns the component on.** As copied, it changes no sign-in: your sign-in scripts still sign people in after the first step. In every script that signs someone in, replace `cx.session.sign_in(...)` by the lines below. With the `accounts` component that is `scripts/accounts/login`; with `oauth-signin`, each finish script; with `magic-link`, `magic/open`.

In the script's `spec.toml`: add `"two_factor"` to `read` and `"two_factor_challenges"` to `write` under `[effects]`, add `challenge = "text"` to `[output]`, change `redirect` to `"/login/second?challenge={challenge}"`, and add:

```toml
[query.second_step]
sql = "SELECT user_id FROM two_factor WHERE user_id = :user_id AND confirmed_ms IS NOT NULL"
args = { user_id = "int" }
returns = "scalar:int?"

[query.owe_second_step]
sql = "INSERT INTO two_factor_challenges (user_id, role, token_hash, created_ms, expires_ms) VALUES (:user_id, :role, :token_hash, :now, :expires_ms)"
args = { user_id = "int", role = "text", token_hash = "text", now = "int", expires_ms = "int" }
returns = "exec"
```

In its `body.rs`, where it said `cx.session.sign_in(user.id, &user.role); Ok(Output { user_id: user.id })`:

```rust
    // Someone who has a second step is not signed in by the first alone: the browser gets
    // a token for the sign-in that is owed (stored as its hash, good for five minutes).
    if cx.db.second_step(user.id)?.is_some() {
        let challenge = cx.rng.token();
        cx.db.owe_second_step(user.id, &user.role, &sha256_hex(&challenge), cx.now, cx.now + 5 * 60_000)?;
        return Ok(Output { user_id: 0, challenge });
    }
    cx.session.sign_in(user.id, &user.role);
    Ok(Output { user_id: user.id, challenge: String::new() })
```

- A form post then always goes to `/login/second`: with a challenge it shows the form for the code; without one, the caller is signed in and is sent on to `/account` at once. A client that reads JSON looks at `challenge`: empty means signed in.
- Give the script examples for both: a user with a row in `two_factor` gets a challenge and `session = "unchanged"`; a user without one is signed in.
- **Every way in needs it.** A sign-in script you leave as it was is a way around the second step. A password reset is not a sign-in in the `accounts` component (it sends to `/login`), which is right: resetting a password must not skip the step.

## After adding

1. **Do "The second step"** in each sign-in script.
2. **Set `ISSUER`** at the top of `scripts/two_factor/begin/body.rs`: your app's name as the authenticator app will show it.
3. **Link to `/account/two-factor`** from the account page.

## How it works

- **The code** is `totp(secret, time)` from the runtime: HMAC-SHA-1 over the thirty-second step, six digits, which is what authenticator apps compute (the runtime has the helper because a body has no bytes of a hash to work with; SHA-1 is used for nothing else). A code of the step before or after is taken too, because clocks differ.
- **A code works once.** The step a code was taken for is remembered (`last_step`), and only a code of a later step is taken: someone who watched a code being typed cannot use it again.
- **The secret is stored as it is**, because both sides compute from it. It is shown in the answer of `begin` and never again; no page prints it. Whoever can read your database can make codes: that is true of every TOTP server, and a reason to keep database backups as safe as the database.
- **Recovery codes**: eight, 64 bits each from the system, shown once in the answer of `confirm`, stored as SHA-256, each good once. Turning the step off and on again makes new ones.
- **The second step is limited twice.** Each sign-in has five tries, counted in its row and kept even though the try failed (a wrong code is an answer, not an error: an error would undo the count with everything else the call wrote). And the script takes ten calls a minute from one address. A sign-in that is owed lasts five minutes.
- **The role** a session gets is the one the first step found, carried in the challenge's row; the second step looks nothing up in your users table, so the component expects nothing of it.

## What is safe to change

- How many recovery codes (`CODES`), how long a sign-in may owe its second step (the five minutes in the lines you pasted), the texts, where someone is sent afterwards (`/account` in `second_page/view.html`).
- The label an authenticator app shows (`begin/body.rs`: put the user's address in place of `user-<id>`, read from your users table).
- Requiring the step for a role: in your sign-in script, refuse to sign in an admin who has no row in `two_factor`, and send them to `/account/two-factor` first.

Keep: `last_step` and the "later step only" rule, hashed recovery codes and their single use, the five tries per sign-in and that a wrong code is counted, the hashed challenge, and that no script prints the secret after `begin`.
