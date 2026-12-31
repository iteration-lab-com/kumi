# magic-link

Sign in by a mailed one-time link, for a Kumi app that has users: no password is typed. The files are yours now: this folder (`components/magic-link/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `magic/request_page`, `magic/request` | `GET`, `POST /login/link` | Asks for a link by address. Answers the same for every address; mails one account at most once a minute. |
| `magic/open_page` | `GET /login/link/open?token=…` | Where the link leads: says whether it is still good, holds the button. |
| `magic/open` | `POST /login/link/open` | Signs in with the token and uses the link up. |

The table `magic_links` (at the end of `schema.sql`). It expects your `users` table to have `id`, `email` (stored in lower case, as the `accounts` component stores it) and `role`.

## After adding

1. **Set `SITE`** at the top of `scripts/magic/request/body.rs`: the mailed link starts with it. How mail is delivered is the server's setting (`KUMI_MAIL`).
2. **Link to `/login/link`** from your sign-in page.
3. **With the `two-factor` component**: do its README's "The second step" in `scripts/magic/open`, or a mailed link is a way around the second step.

## How it works

- **A link is a token**, 128 bits from the system (`cx.rng.token()`). Only its SHA-256 is stored, with when it runs out (fifteen minutes) and when it was used: a link works once.
- **Opening the link signs nobody in.** The page it leads to holds a button, and the button is the `POST` that signs in. Mail programs and scanners open the links in a mail before a person does; a link that signed in on `GET` would be used up by them, or sign in a scanner.
- **One answer for every address.** `request` says "sent" whether or not the address has an account, and mails only real ones. (As with every such form, the answer comes a little later for a real address, which writes a row and queues a mail.)
- **Two limits on asking**: five a minute per address of the caller, and one mail a minute per account, whoever asks: the form cannot be used to fill someone's mailbox.
- **One good link per account**: a new one ends the ones before it.
- **Whoever reads the mailbox is the user.** That is all a mailed link proves, and with this component it is enough to sign in: an account is as safe as its mailbox. An app that wants more adds the second step.

## With the accounts component: one table for both

`magic_links` has the columns of `accounts`' `account_tokens` without `kind`. To keep one table: add `'magic'` to the `CHECK` on `account_tokens.kind` (with a migration), point the four queries here at `account_tokens` with `kind = 'magic'` (`INSERT ... (user_id, kind, token_hash, ...) VALUES (:user_id, 'magic', ...)`, `... WHERE kind = 'magic' AND ...`), and drop `magic_links`. A link of one kind then does nothing as another, as there. And since opening a link shows the mailbox is theirs, `open` may confirm the address too: `UPDATE users SET verified_ms = COALESCE(verified_ms, :now) WHERE id = :id`.

## What is safe to change

- How long a link lasts (`MINUTES`), the limits, the texts of the mail and the pages, where `open` sends the browser (`redirect`).
- Making accounts for addresses that have none (in `request`, with your users table's columns): then the answer no longer hides who has an account, because everybody gets a mail.

Keep: the hashed token and its single use (`AND used_ms IS NULL` in `use_link`), the button between the link and the sign-in, the one answer in `request`, both limits, and the examples that prove each.
