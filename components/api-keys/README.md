# api-keys

API keys for a Kumi app: a signed-in user creates, lists and revokes keys at `/api-keys`, and a request that carries one is made by its owner, for every script. The files are yours now: this folder (`components/api-keys/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `api_keys/create` | `POST /api-keys` | Makes a key for the caller and returns it. This answer is the only place the key ever is. |
| `api_keys/list` | `GET /api-keys` | The caller's keys (name, first characters, created, last used, revoked) and the form. |
| `api_keys/revoke` | `POST /api-keys/:id/revoke` | Revokes one of the caller's keys. |
| `api_keys/whoami` | `POST /api/whoami` | Answers `{"user_id": 7}`: for a client to check the key it holds. |

The table `api_keys` (at the end of `schema.sql`), `static/api_keys.js` (the form on the list page).

## How a key is kept

- A key is `ek_` and 32 hex characters from `cx.rng.token()`: on a server, 128 bits read from the operating system for that key. (Before kumi made tokens that way a key had 64 bits, and the stored hash together with the `prefix` column left 48 to try: keys made by an app built with an older kumi should be revoked and made again.)
- Only `sha256_hex(key)` is stored, in `key_hash`, and the first seven characters in `prefix`. A fast hash is right here and wrong for passwords: a key is long and random, so there is nothing to guess; a password is chosen by a person and needs `cx.password`.
- A lookup is by the hash (`key_hash` is `UNIQUE`, which is its index), so a key is never compared character by character. The server does the hashing: the query in `kumi.toml` is handed the hash, never the key.
- A browser gets the key from `static/api_keys.js`, which sends the form and shows the answer. A plain form post is answered with a redirect, which could not carry the key. Without the script the form makes nothing.

## After adding

1. Add the `[api_keys]` table to `kumi.toml` (below). Without it keys can be made and listed, and no script takes one.
2. Link to `/api-keys` from your layout.

## Accepting a key

In `kumi.toml`:

```toml
[api_keys]
query = "SELECT user_id FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL"
used = "UPDATE api_keys SET last_used_ms = :now WHERE key_hash = :key_hash"
```

**A key travels in the `Authorization` header and nowhere else.** Never in an address (`?api_key=…`): addresses are written to access logs, kept in browser histories and sent on as `Referer`. Never in a body field either: version 1 of this component took `api_key` in the JSON body, and a field with that name invites the same key into a query string one day. The server reads a key from the header only.

A request that carries `Authorization: Bearer ek_...` is then made by the key's owner, for **every** script with `actor = "user"`: the server hashes the key, asks `query`, and the row's `user_id` is `cx.actor.id`. A script is not changed and cannot tell a key from a session.

```
curl -X POST https://your.app/api/whoami -H 'authorization: Bearer ek_...'
```

- A key the query does not find (unknown, revoked) is nobody: `401`. A request that names a key is not also a session, whatever cookie came with it.
- `used` notes the key's use, at most once a minute per key, so a client that reads with a key does not make every request a write. Leave the line out and `last_used_ms` stays empty.
- **A key never opens the dashboard** (`/_kumi`), whatever role its row gives: the dashboard takes a session, a person who signed in. A key is made to be put into programs.
- **A revoked key is nobody at the next request, and a live page opened with it ends within a few seconds**: the server asks the query about the key of every open stream again every three seconds.
- A key carries no role: its caller has the role `user`. To give keys a role, add a `role` column and return it second: `SELECT user_id, role FROM api_keys ...`.
- The typed clients take a key: `new Kumi({ baseUrl, apiKey })` in TypeScript, `apiKey:` in Swift and Kotlin.
- Send a key in the header, never in an address: what a `GET` is given in its address ends up in logs and browser history.

## What is safe to change

- The prefix `ek_`, the limit of 20 live keys (`MOST` in `create/body.rs`), the rate limits, every text in the view.
- The `used` line in `kumi.toml`: remove it if nobody reads when a key was last used.
- Adding `REFERENCES users (id)` to `api_keys.user_id` (with a migration), when your users table is called that.
- Roles: a key carries no role, and its caller has the role `user`. If keys need one, add a `role` column and return it second from the query in `kumi.toml`.

Keep: the hash (never store or log a key), `revoked_ms IS NULL` in the query of `[api_keys]`, and the examples that prove what is stored.
