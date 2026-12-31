# activity-feed

Activity feeds for a Kumi app: any script says what happened and whose feed shows it, each user has a live page of their own feed, and a team has one for its members. The files are yours now: this folder (`components/activity-feed/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `activity/mine` | `GET /activity` | The caller's own feed, newest first, fifty to a page; updates by itself. |
| `activity/team` | `GET /activity/team/:id` | A team's feed, for its members. Closed (403) until you say who is in a team. |
| `activity/record` | `POST /activity` | For role `admin`: puts an entry into a feed by hand. The working example of the query below. |

The table `activity` (at the end of `schema.sql`), `partials/activity_entry.html` (one entry), and one development row in the seed file.

## After adding

1. **Record from your scripts** (below): without that, the feeds stay empty.
2. **For team feeds, say who is in a team** (below).
3. **Link to `/activity`** from your layout.

## Recording from a script

Scripts share no code, so a script that records holds the query itself. In its `spec.toml`, add `"activity"` to `write` under `[effects]`, and:

```toml
[query.record]
sql = "INSERT INTO activity (audience_kind, audience_id, actor_id, verb, summary, link, created_ms) VALUES (:audience, :audience_id, :actor_id, :verb, :summary, :link, :now)"
args = { audience = "text", audience_id = "int", actor_id = "int?", verb = "text", summary = "text", link = "text", now = "int" }
returns = "exec"
```

and in its `body.rs`, where the thing has happened:

```rust
    cx.db.record("user", invoice.owner_id, Some(cx.actor.id), "invoice.paid", &format!("Invoice {} was paid", invoice.id), &format!("/invoices/{}", invoice.id), cx.now)?;
```

- **Whose feed**: `"user"` and a user's id, or `"team"` and a team's id. An entry is in one feed; record it once for each feed it belongs in (the owner's and the team's are two lines).
- **`verb`** is a short fixed name (`invoice.paid`): do not put ids in it. **`summary`** is the sentence people read; a template escapes it, so it is text, never markup. **`link`** is a path of your app or `''`. **`actor_id`** is who did it; `None` when a job did.
- The entry is written in the script's own transaction: a call that fails records nothing, and a feed that is open in a browser shows the entry a moment after the call commits.
- A job records the same way.

## A team's feed

`activity/team` takes a team's id from the address, and an id is a claim, not a right: as copied, its body's `member` says no to everyone. Give the script the query your app decides membership with, and ask it in `member`. With the `teams` component, in `scripts/activity/team/spec.toml` (add `"team_members"` to `read`):

```toml
[query.me]
sql = "SELECT role FROM team_members WHERE team_id = :team_id AND user_id = :user_id"
args = { team_id = "int", user_id = "int" }
returns = "one?"
```

and in `member`: `Ok(cx.db.me(team_id, cx.actor.id)?.is_some())`. Then write the two examples the component could not: a member reads the feed, someone else gets `forbidden`.

## How it works

- **A feed is rows with an audience.** `mine` reads `audience_kind = 'user' AND audience_id = <the caller>`; nobody reads another user's feed, and a team's entry with the same number is not a user's.
- **Live**: both pages watch `activity.audience_id`, so a page is rendered again only when an entry for that user or team is recorded.
- **Fifty to a page**, with an "Older" link that starts below the last entry shown (`?before=<id>`), answered by the index `activity_feed`.
- **A feed is not an audit log.** Entries are what you chose to show someone; they can be deleted and say nothing about what was not recorded. For a record of what was done, by whom, that admins read: the `audit-log` component.

## What is safe to change

- What an entry holds and shows (add columns with a migration, to `record` and to the partial), the texts, how many a page shows (`PAGE` and the `LIMIT`, together).
- Removing `activity/record` when nobody records by hand: the query then lives only in your own scripts. Removing `activity/team` when the app has no teams.
- Deleting old entries: a scheduled job of your own (`DELETE FROM activity WHERE created_ms < :cutoff`, with an index on `created_ms` or `allow_scan`).

Keep: the audience in every query that reads a feed, `member` in `activity/team` with `Ok(false)` until it asks your app, links as paths of the app, and the examples that prove each.
