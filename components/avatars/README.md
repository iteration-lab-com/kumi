# avatars

A picture per user for a Kumi app: a user uploads one, replaces it, removes it, and your pages show it. It works with any users table (it keeps a table of its own, by the user's id), so it fits the `accounts` component and an app with accounts of its own. The files are yours now: this folder (`components/avatars/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `avatars/show` | `GET /account/avatar` | The caller's own picture, the form that sets another, the button that removes it. |
| `avatars/set` | `POST /account/avatar` | Sets the caller's picture: PNG, JPEG, GIF or WebP, at most one megabyte. |
| `avatars/remove` | `POST /account/avatar/remove` | Removes it. |

The table `avatars` (at the end of `schema.sql`) and `partials/avatar.html`: one picture, given the id of its file.

## After adding

1. **Link to `/account/avatar`** from the account page.
2. **Show pictures where users are shown** (below).
3. **On PostgreSQL, give the server a folder**: `KUMI_FILES=<folder>` ([docs/deploy.md](../../docs/deploy.md), "Kept files"). On SQLite the files live in `<database file>.files`.

## A picture on your own page

On a page that shows a user (the account page, a list of members, the author of a comment), in `spec.toml`: add `"avatars"` to `read`, and the picture to the query that reads the user, with a join:

```toml
[query.me]
sql = "SELECT u.email, u.name, a.file AS picture FROM users u LEFT JOIN avatars a ON a.user_id = u.id WHERE u.id = :id"
```

`picture` is the file's id, or NULL for a user without one. In the view:

```html
{% if user.picture %}{% include "avatar.html" with user.picture %}{% end %}
```

The partial prints an `<img>` whose address the server signs for one to two hours (`| file_url`).

## How it works

- **The picture is a file kumi keeps** (`cx.files.keep`), stored once by the hash of its bytes; this table holds the id. Setting another lets the one before go; so does removing.
- **Only pictures, by what the bytes are**: PNG, JPEG, GIF and WebP are recognised by their first bytes, whatever the sender calls the file. SVG is not taken: it is a document that can carry script, and a user's picture is shown to other users.
- **A picture is seen by whoever sees a page that prints it.** That is what a picture of a user is for; the address in the page works for an hour or two for anyone who has it. Print it only on pages where the user may be seen.
- **One megabyte** is the limit, and the picture is served as it was uploaded: nothing is resized. Keep the limit small, or show pictures at their natural size only where few are on a page.

## What is safe to change

- The limit and the types (`max_bytes`, `accept` in `set/spec.toml`, and the `accept` of the form's input), the size the partial shows, the texts.
- Where the pages live (`route` in the three specs, the forms' `action` in the view).

Keep: `user_id = :user_id` in every query (a user sets and removes their own), `accept` as a list of picture types without SVG, `cx.files.forget` for the picture that is replaced or removed, and the examples that prove each.
