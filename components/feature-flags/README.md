# feature-flags

Feature flags for a Kumi app: on or off for everyone, for single users, for single teams. A script asks with `cx.flags`, which costs no query, and an admin page sets them. The files are yours now: this folder (`components/feature-flags/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `flags/check` | `GET /flags/:name` | Whether a flag is on for the caller (`{"on": true}` for a client that asks for JSON). The shortest script that asks a flag. |
| `flags/list` | `GET /admin/flags` | Every flag and whom it is for, with the form that sets one. For `role:admin`. |
| `flags/set` | `POST /admin/flags` | Turns a flag on or off for everyone, a user or a team; makes the row when there is none. For `role:admin`. |
| `flags/remove` | `POST /admin/flags/:id/remove` | Removes one row. For `role:admin`. |

The table `feature_flags` (at the end of `schema.sql`): `name`, `scope` (`all`, `user` or `team`), `subject_id` (the user's or the team's id; 0 for everyone), `enabled` (1 or 0). An example flag in the seed file.

## After adding

1. Ask flags where the app should differ (below).
2. Link to `/admin/flags` from your layout, for admins; change `actor` in `flags/list`, `flags/set` and `flags/remove` if your admins have another role.

## Asking a flag

In the script's `spec.toml`:

```toml
[effects]
flags = "feature_flags"
```

and anywhere in its `body.rs`:

```rust
if cx.flags.on_for_user("new-checkout", cx.actor.id) { /* the new way */ }
```

- `cx.flags.on(name)`: for everyone. `cx.flags.on_for_user(name, user_id)` and `cx.flags.on_for_team(name, team_id)`: the row of their own when there is one, otherwise what holds for everyone. A flag nobody made is off, so a script can ask about a flag before anyone has set it.
- **It costs no query.** The server keeps the table in memory, reads it at start, and reads it again when a row changes, which it learns the way live pages do; with several servers on one PostgreSQL database, each learns it a moment after the commit. So a change made on the admin page is in effect within moments, without a restart, and a script that asks five flags pays for none.
- **In an example, the seed decides**: `seed = "INSERT INTO feature_flags (name, scope, subject_id, enabled) VALUES ('new-checkout', 'all', 0, 1)"`. Write one example with the flag on and one with it off: a flag is two behaviours, and both are the script's contract.
- A view cannot ask a flag. Ask in the body and put the answer in `[output]` (`new_checkout = "bool"`), then `{% if new_checkout %}` in the view.

## How it works

- A row for a user or a team counts *instead of* the row for everyone: that is how a flag is on for all but one customer, or off for all but the team that tests it.
- "Team" is whatever your app calls a group with an id (the `teams` component's `teams.id`, an organisation). The component does not check that the id exists.
- A flag that every script has stopped asking does nothing: remove its rows.

## What is safe to change

- The admin page and who may use it.
- Percentages or dates ("on for 10 % of users", "on from Monday"): compute them in the script from `cx.actor.id` or `cx.now`, next to `cx.flags.on(...)`; the table stays what it is.
- Removing `flags/check` if no client asks.

Keep: the four columns the server reads (`name`, `scope`, `subject_id`, `enabled`) and the `UNIQUE (name, scope, subject_id)`; and the name of the table in every `flags = "..."` (an app has one flags table).
