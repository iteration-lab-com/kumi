# audit-log

A record of what was done in the app: who, what, to what, when. One table, one query that any script adds to write to it, and a page for admins. The files are yours now: this folder (`components/audit-log/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `audit/list` | `GET /audit` | The log, newest first, fifty to a page (`?before=<id>` is the next page), all of it or one subject's (`?subject=invoice:17`). For `role:admin`. |
| `audit/note` | `POST /audit` | Records a note by hand. For `role:admin`. Its query and its one line are the pattern below. |

The table `audit_log` (at the end of `schema.sql`): `at_ms`, `actor_id` (NULL when a job did it), `action` (`invoice.void`), `subject` (`invoice:17`), `detail`.

## After adding

1. Decide which scripts should leave a record, and add the query and the line to each (below).
2. Link to `/audit` from your layout, for admins.
3. If your admins have another role than `admin`, change `actor` in both specs.

## Recording from a script

Scripts share no code, so a script that records holds the query itself. In its `spec.toml`, add `"audit_log"` to `write` under `[effects]`, and:

```toml
[query.audit]
sql = "INSERT INTO audit_log (at_ms, actor_id, action, subject, detail) VALUES (:at_ms, :actor_id, :action, :subject, :detail)"
args = { at_ms = "int", actor_id = "int?", action = "text", subject = "text", detail = "text" }
returns = "exec"
```

and in its `body.rs`, after the change it records:

```rust
cx.db.audit(cx.now, Some(cx.actor.id), "invoice.void", &format!("invoice:{}", invoice.id), "")?;
```

- The entry is written in the script's own transaction: a call that fails leaves no entry, and an entry is never there without the change.
- A job has no caller: pass `None` for the actor.
- Say it in an example of that script, so the record is part of its contract: `db = [{ sql = "SELECT action FROM audit_log WHERE subject = 'invoice:1'", is = "invoice.void" }]`.
- Keep `action` a short fixed name and `subject` as `<kind>:<id>`: the page links each subject to its history, which works when a thing is always named the same way.

## What is safe to change

- The page size (`PAGE` in `list/body.rs`, together with `LIMIT 51` in its query: always one more than a page), the columns shown, who may see the page.
- `detail`: plain text of at most what you give it. Put what changed there (`"total 300.00 -> 250.00"`), never a secret or a password.
- Adding columns (an IP address, a request id) with a migration, and to the query in each script that records.
- Removing `audit/note` if nobody should write entries by hand: the query then lives only in your own scripts.

Keep: rows are only ever added by scripts (no script updates or deletes them; whoever has the dashboard's role can change a row there, and the dashboard's own audit trail says who did; give old rows to a job of your own if they must go after a time), and the page stays behind a role.
