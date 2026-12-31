# starter

What an ordinary app starts with, already working: accounts, teams, API keys, an audit log, notifications and feature flags. It was made by one command, and a test holds that the command still makes exactly this folder:

```
kumi init starter --with accounts,teams,api-keys,audit-log,notifications,feature-flags
```

Nothing here is a dependency. Every file is ordinary Kumi code that this app owns: read it, change it, delete what you do not need.

## What you get

| Where | What |
|---|---|
| `/signup`, `/login`, `/account`, `/forgot`, `/reset`, `/verify` | Accounts with a password: sign-up, sign-in, sign-out here and everywhere, a changed password, a reset and a confirmation by a mailed link. |
| `/teams` | Teams: make one, invite people by mail, roles (owner, admin, member), leave and remove. |
| `/api-keys`, `POST /api/whoami` | API keys: shown once, stored hashed. A request with `Authorization: Bearer ek_...` is its owner for every script a signed-in user may call. |
| `/notifications` | A list per user that updates by itself, and mail for the kinds a user chose. |
| `/audit` (admins) | The audit log: what was done, by whom, to what. |
| `/admin/flags` (admins), `/flags/<name>` | Feature flags for everyone, one user or one team; a script asks `cx.flags`. |
| `/` | A home page, and a layout that links to all of the above for whoever is signed in. |

42 scripts, 205 tests (each script's examples and a property test), all passing as it is.

## Run it

```
cd examples/starter
kumi test      # the whole suite; the first run on a machine builds SQLite, under a minute
kumi serve     # http://127.0.0.1:8080, on a database of its own under .kumi/
```

Open http://127.0.0.1:8080 and sign in as **ada@dev.example** or **grace@dev.example**, password **`kumi-demo`**: two accounts the development database starts with, who own the example team, notifications and flag you see (they are rows of `seed.sql`; a server you deploy starts without them). Ada is an admin: her home page shows the audit log and the feature flags. Or sign up: your account is new and starts with nothing. Mail is not sent under `kumi serve`: each message is printed where the server runs, and the link to confirm your address is in it.

**Make yourself an admin.** An account that signs up starts as a `user`. Open http://127.0.0.1:8080/_kumi (the dashboard, open on this machine while you develop), find your row in `users`, set `role` to `admin`, and sign in again: a session keeps the role it was given. The home page then shows the audit log and the feature flags. On a server you deploy nobody is an admin until one row is changed like this (there it is one `UPDATE`).

## Where to change things

- **What a page looks like**: `layouts/main.html` is around every page; each page's own HTML is `scripts/<part>/<page>/view.html`.
- **What a script does**: `scripts/<part>/<name>/spec.toml` is its contract (route, who may call it, input, output, SQL, examples) and `body.rs` its logic. Change both and run `kumi test`: the examples say whether it still does what it promises.
- **The tables**: `schema.sql`. `kumi migrate new <name>` writes the step for a database that already has rows.
- **Your first own script**: `kumi new notes/add`, then `kumi show notes/add` for what its body can use. `kumi docs` is the whole guide; `kumi docs short` fits an agent's instructions.
- **Each component's notes**: `components/<name>/README.md` says how it works, what it leaves to you and what is safe to change. Leave the files in `components/` as they are: they are the copies the scripts were made from, and `kumi component update <name>` needs them to bring in a newer version.

## Before it meets real people

1. Set `SITE` to your app's address at the top of `scripts/accounts/signup/body.rs`, `forgot/body.rs`, `resend_verification/body.rs`, `scripts/teams/invite/body.rs` and `scripts/notifications/send/body.rs`: the links in mail start with it.
2. Give the server a way to send mail and a secret of its own (`KUMI_MAIL`, `KUMI_SECRET`): [docs/deploy.md](../../docs/deploy.md).
3. Record what matters in the audit log, notify people, and put features behind flags: three components wait for your scripts to call them, each by a query and a line its README gives (`components/audit-log/README.md`, `notifications`, `feature-flags`).
4. Billing: `kumi add stripe-billing` (it needs your Stripe keys before the server starts, which is why it is not in here).
