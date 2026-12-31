# attachments

Files attached to any row of a Kumi app: a thing is named by a kind and an id (`invoice`, 17), so one table and three scripts serve every kind of thing the app has. The files are yours now: this folder (`components/attachments/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `attached/add` | `POST /attachments` | Attaches a file to something: a PDF, a picture or plain text, at most ten megabytes. |
| `attached/list` | `GET /attachments/:kind/:id` | The files of one thing, with a link to each and the form; updates by itself. |
| `attached/remove` | `POST /attachments/:id/remove` | Removes a file the caller attached. |

The table `attached_files` (at the end of `schema.sql`) and `partials/attached_file.html`, one file as HTML.

## After adding

1. **Decide who may attach to what** (below). As copied, `add` and `list` answer `403` for every kind.
2. **Put a row's files on the page that shows the row** (below), or link to `/attachments/<kind>/<id>`.
3. **On PostgreSQL, give the server a folder**: `KUMI_FILES=<folder>` ([docs/deploy.md](../../docs/deploy.md), "Kept files", also says what to back up). On SQLite the files live in `<database file>.files`.

## Decide who may attach to what

A file is on "invoice 17", and only your app knows whose invoice 17 is. An id in a request is a claim, not a right, and here a wrong answer hands out files: the list prints an address for each file that opens it. So both bodies end with `may_see`, which says no until you add, per kind, the query your app already uses to decide who sees the thing, and an arm:

```toml
# in scripts/attached/add/spec.toml and scripts/attached/list/spec.toml; add "invoices" to read under [effects]
[query.my_invoice]
sql = "SELECT id FROM invoices WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"
```

```rust
// in may_see, in both bodies
"invoice" => Ok(cx.db.my_invoice(id, cx.actor.id)?.is_some()),
```

Then write the examples the component could not: the owner attaches and lists, someone else gets `forbidden` and no file is kept (`db = [{ sql = "SELECT COUNT(*) FROM kumi_files", is = 0 }]`).

## Files on your own page

On the page that shows the thing (`invoices/show`), in `spec.toml`: add `"attached_files"` to `read`, `"attached_files.subject_id = input.id"` to `watch`, `files = "rows:files"` to `[output]`, and the query, with your kind written in:

```toml
[query.files]
sql = "SELECT id, file, name, size, content_type, created_ms, (user_id = :me) AS mine FROM attached_files WHERE subject_kind = 'invoice' AND subject_id = :id ORDER BY id LIMIT 100"
args = { me = "int", id = "int" }
cols = { mine = "bool" }
returns = "many"
```

In `body.rs`: `let files = cx.db.files(cx.actor.id, input.id)?;` and `files` in the output. In `view.html`:

```html
<ul>{% for f in files %}{% include "attached_file.html" with f %}{% end %}</ul>
<form method="post" enctype="multipart/form-data" action="/attachments"><input type="hidden" name="kind" value="invoice"><input type="hidden" name="id" value="{{ invoice.id }}"><input type="file" name="doc" required><button>Attach</button></form>
```

The page already decides who may see the thing, so whoever may see the page sees its files. Both forms send the browser back to the page they were on.

## How it works

- **The file is kept by kumi** (`cx.files.keep`): stored once by the hash of its bytes, with a row of its own; this table holds the id kumi gave it, and the name, size and type to show. A call that fails keeps nothing.
- **What is taken**: PDF, PNG, JPEG, GIF, WebP, plain text and CSV, by what the bytes are and not by what the sender calls them (a page of HTML named `receipt.pdf` is refused). At most ten megabytes a file, twenty files a thing.
- **A link is an address signed by the server**, good for one to two hours: `{{ file | file_url }}`. Whoever has it can open the file until it runs out, signed in or not, which is why the page that prints it is the check. Pictures and PDFs open in the browser; everything else downloads; nothing is ever run as part of your site.
- **Removing**: whoever attached a file removes it (`user_id = :user_id`). The row goes with the call, the bytes once nothing else names them.
- **Live**: the list watches `attached_files.subject_id`, so an open page shows a new file by itself.

## What is safe to change

- The types and the size taken (`accept`, `max_bytes` in `add/spec.toml`), how many a thing holds (`MOST`), the texts, what a file shows (the partial).
- Letting the owner of the thing remove any file on it: in `remove`, ask `may_see` for the file's subject instead of comparing the user.
- Several files at once: `doc = { type = "list:file", max_items = 5, ... }` and a loop in the body.

Keep: `may_see` in `add` and `list` with an arm per kind and `Ok(false)` for everything else, the check before `cx.files.keep`, `accept` as a list (never any file), `user_id = :user_id` in `remove`, and the examples that prove each.
