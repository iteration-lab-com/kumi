# accounts

Accounts with a password for a Kumi app that has none yet: sign-up, sign-in, sign-out here and everywhere, a changed password, a reset by a mailed link, and a mailed link that confirms the address. The files are yours now: this folder (`components/accounts/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `accounts/signup_page`, `accounts/signup` | `GET`, `POST /signup` | Creates an account, signs in as it, mails the confirmation link. |
| `accounts/login_page`, `accounts/login` | `GET`, `POST /login` | Signs in. One answer for an unknown address and a wrong password. 20 tries a minute per address. |
| `accounts/logout` | `POST /logout` | Signs out on this device. |
| `accounts/logout_everywhere` | `POST /logout-everywhere` | Ends every session of the caller (`cx.session.end_all`). |
| `accounts/account` | `GET /account` | The caller's account, with the forms below. |
| `accounts/change_password` | `POST /account/password` | Changes the password given the current one; every other session ends. |
| `accounts/forgot_page`, `accounts/forgot` | `GET`, `POST /forgot` | Mails a reset link, good once, for an hour. Answers the same whether or not the address has an account. 5 a minute per address. |
| `accounts/reset_page`, `accounts/reset` | `GET`, `POST /reset` | Sets a new password with the link's token; every session of the account ends. |
| `accounts/verify_page`, `accounts/verify` | `GET`, `POST /verify` | Confirms the address with the mailed link's token. |
| `accounts/resend_verification` | `POST /account/verify` | Mails a new confirmation link. |

Tables (at the end of `schema.sql`): `users` (`id`, `email`, `name`, `role`, `password_hash`, `verified_ms`, `created_ms`) and `account_tokens` (the mailed links, as hashes).

## Two accounts to start with, in development

`seed.sql` got two rows of `users`: **ada@dev.example** and **grace@dev.example**, both with the password **`kumi-demo`**, both confirmed. Ada has the role `admin`, so the pages other components keep for admins (an audit log, feature flags) are open to her in development; Grace has the role `user`. `kumi serve` makes its development database from the seed file, so you can sign in at once; the development rows of other components (a team, a notification, a flag) belong to these two, and an account you sign up yourself is a third and starts with nothing. The property tests start from the same rows.

A seed file is for development: a server you deploy creates its database from `schema.sql` alone and has no account until someone signs up, and no admin until a row of `users` is given the role by hand. Delete the two rows from `seed.sql` if you would rather start empty (then also the rows of other components that name users 1 and 2).

## An app that already has a users table

`kumi add accounts` refuses there (`E053`: the table `users`, and the routes `/login`, `/signup` and the rest, each named with the app's script that has it). That is on purpose: two sets of accounts in one app is never what was meant, and the component cannot know which columns an existing table has. Take what you lack by hand instead: `kumi add accounts --from <a copy of this folder>` after removing the scripts you already have and pointing the others' queries at your table, or copy single scripts (`forgot`, `reset`, `verify`) and their table `account_tokens` out of the folder.

## After adding

1. **Set `SITE`** at the top of `scripts/accounts/signup/body.rs`, `forgot/body.rs` and `resend_verification/body.rs` to the address your app is served at: the mailed links start with it. How mail is delivered is the server's setting (`KUMI_MAIL`); under `kumi serve` it is printed.
2. **Add `login = "/login"` to `kumi.toml`**: a signed-out browser that asks for a page is then sent there.
3. **Link to `/account`** and put a sign-out form in your layout: `{% if actor %}<form method="post" action="/logout"><button>Sign out</button></form>{% else %}<a href="/login">Sign in</a>{% end %}`.
4. **Make the first admin of a server you deploy.** Every account that signs up starts with the role `user`, and nothing here hands out another: the pages other components keep for admins (an audit log, feature flags) are closed until a row of `users` says `role = 'admin'`. Sign up, set your own row's role (on a server it is one `UPDATE users SET role = 'admin' WHERE email = '...'`; under `kumi serve` the dashboard at `/_kumi` edits tables), and sign in again, because a session keeps the role it was given. In development there is nothing to do: Ada, one of the two accounts of the seed file, is an admin.
5. **Other tables point at `users (id)`**: `owner_id INTEGER NOT NULL REFERENCES users (id)`, and scripts scope their queries by `cx.actor.id`.

## How it works

- **Passwords** are hashed by `cx.password` (scrypt, in the runtime), before the script's first query so no writer waits on a hash. The stored text carries its cost.
- **One answer at sign-in.** An unknown address and a wrong password get the same error and take the same time (`verify_absent`). `forgot` answers "sent" for any address and mails only real ones. `signup` does say that an address is taken: it has to.
- **A mailed link is a token**, 32 hex characters from `cx.rng.token()` (the generator is seeded with 64 bits from the system per call). Only its SHA-256 is stored, with a kind (`verify` or `reset`), an expiry and the time it was used: a link works once, and a link of one kind does nothing as the other.
- **A new password voids every reset link that is still open**, the one that was used and any older one in the same mailbox, whether the password was reset or changed on the account page: a link mailed while the old password stood sets no third one.
- **What a watcher can still tell.** `forgot` answers the same for every address, but for an address with an account it also writes a row and queues a mail, so its answer comes a little later: someone who measures many answers can tell which addresses have accounts. Sign-up says it outright (it has to). And sign-in is limited per network address (20 a minute), not per account: one password tried against many accounts from many addresses is not slowed by it. If either matters to you, put a limit per account in `login` (a counter column on `users`) and send the mail of `forgot` from a job.
- **A reset ends every session** of the account, and a changed password ends every other one: `cx.session.end_all`. A reset also confirms the address, since whoever read the mail has shown it to be theirs.
- **The role** in `users.role` is given to the session at sign-in and is as old as the session. After changing someone's role, call `cx.session.end_all(their_id)` in the script that changes it.
- **Addresses are stored in lower case** and compared that way.

## What is safe to change

- Password rules (`min = 8` in three specs), how long links last (`DAYS`, `MINUTES`), the rate limits, every text of the mails and pages, where each action sends the browser (`redirect`).
- More columns on `users`, and more fields on the sign-up form.
- Requiring a confirmed address: in the scripts that need it, read `verified_ms` and return a declared error while it is NULL.
- Removing `accounts/signup` and its page, when accounts are made by an admin.

Keep: the hash before the first query, the one answer at sign-in, the hashed tokens (never store or log a token), `end_all` after a reset, the rate limits on `login`, `forgot` and `reset`, and the examples that prove each.
