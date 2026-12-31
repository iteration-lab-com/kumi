# notifications

Notifications inside a Kumi app: each user has a list of what they were told, with an unread count, on a page that updates by itself; any script can tell a user something with one query; and a user chooses which kinds also come by mail. The files are yours now: this folder (`components/notifications/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `notifications/list` | `GET /notifications` | The caller's notifications, newest first, with the unread count. A live page: it is pushed again when a row of theirs changes. |
| `notifications/mark_read` | `POST /notifications/:id/read` | Marks one of the caller's as read. |
| `notifications/mark_all_read` | `POST /notifications/read-all` | Marks all of the caller's as read. |
| `notifications/send` | `POST /notifications` | Tells a user something, by hand. For `role:admin`. Its queries and lines are the pattern below. |
| `notifications/settings` | `GET /notifications/settings` | The kinds the caller has had, and which are mailed. |
| `notifications/set_mail` | `POST /notifications/settings` | Chooses a kind to get by mail at an address, or stops it. The address is mailed a code, once. |
| `notifications/confirm_mail` | `POST /notifications/settings/confirm` | Confirms the address with that code; from then on the kind is mailed. |

Tables (at the end of `schema.sql`): `notifications` (`user_id`, `kind`, `title`, `link`, `created_ms`, `read_ms`) and `notification_mail` (the kinds a user chose, each with the address). Two development rows in the seed file.

## After adding

1. Decide which scripts tell someone something, and add the queries and the lines to each (below).
2. **Set `SITE`** where a mailed notification is sent (`scripts/notifications/send/body.rs`, and each script you paste the lines into): the link in the mail starts with it.
3. Link to `/notifications` from your layout. If your admins have another role than `admin`, change `actor` in `notifications/send`.

## Notifying from a script

Scripts share no code, so a script that notifies holds the queries itself. In its `spec.toml`, add `"notifications"` to `write` and `"notification_mail"` to `read` under `[effects]`, `mail = true`, and:

```toml
[query.notify]
sql = "INSERT INTO notifications (user_id, kind, title, link, created_ms) VALUES (:user_id, :kind, :title, :link, :now)"
args = { user_id = "int", kind = "text", title = "text", link = "text", now = "int" }
returns = "exec"

[query.mail_for]
sql = "SELECT email FROM notification_mail WHERE user_id = :user_id AND kind = :kind AND confirmed_ms IS NOT NULL"
args = { user_id = "int", kind = "text" }
returns = "scalar:text?"
```

and in its `body.rs`, the lines between the marks in `scripts/notifications/send/body.rs`. A script that never mails needs only `notify` and its one line.

- The row is written in the script's own transaction, and the mail is queued with it: a call that fails tells nobody.
- **The user's open list updates by itself.** Nothing to do for it: `notifications/list` watches `notifications.user_id = actor.id`, and the server pushes it when your script commits a row for that user. Say so in an example of your script: `pushes = [{ page = "notifications/list", actor = { id = 7 } }]`.
- `kind` is a short fixed name (`invoice.paid`): it is what a user chooses mail by, so do not put ids in it. `link` is a path of your app (`/invoices/17`) or `''`.

## How it works

- **The unread count is a query**, `COUNT(*)` over the caller's unread rows through the index on `(user_id, id)`. To show it in every page's header, add that query to the pages that have the header, or make the header a small live page of its own.
- **Mail is opt-in per kind**, and the address is the user's own choice, stored with the choice: the component does not know your users table. A kind appears on the settings page once the user has had one notification of it.
- **An address is mailed only after its mailbox said yes.** The address is whatever a user typed, so it may be someone else's. `set_mail` sends it one mail with a code and stores the code's hash; nothing else goes there until `confirm_mail` got the code back, and `mail_for` reads confirmed rows only (`confirmed_ms IS NOT NULL`: keep that in every copy of the query). Changing the address starts over. What is left is the one mail per try, at most ten an hour per user.
- **A live page per caller.** The list watches by `actor.id`, so each user has their own render; it costs one render per change to their rows.

## What is safe to change

- How many are shown (`LIMIT 50`), the texts, what a notification holds (add a `body` column with a migration, to `notify` and to the view).
- Removing `notifications/send` when nobody sends by hand: the queries then live only in your own scripts.
- Deleting old rows: a scheduled job of your own (`DELETE FROM notifications WHERE read_ms < :cutoff`).
- Taking the mail address from your users table instead, when that table holds addresses you have confirmed: join it in `mail_for`, and drop the `email` column, `set_mail`'s field and `confirm_mail`.

Keep: `confirmed_ms IS NOT NULL` in `mail_for`, `user_id = :user_id` in every query (a notification is its user's and nobody else's), the `watch` line on the list, links as paths of the app, and the examples that prove each.
