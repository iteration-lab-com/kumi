# comments

Comments on any row of a Kumi app. What a comment is about is a kind and an id (`invoice`, 17), so one table serves every page that wants a thread. The files are yours now: this folder (`components/comments/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `comments/thread` | `GET /comments/:kind/:id` | The comments on one thing, oldest first, with the form. A live page. |
| `comments/add` | `POST /comments` | Adds a comment (`kind`, `id`, `body`). A browser goes back to the page the form was on. |
| `comments/remove` | `POST /comments/:id/remove` | Removes one of the caller's own comments. |

The table `comments` (at the end of `schema.sql`) and `partials/comment.html`, one comment as HTML.

## After adding

1. **Decide who may comment on what.** As copied, nobody may: `comments/add` and `comments/thread` answer `403` for every kind, because a comment is on "invoice 17" and only your app knows whose invoice 17 is. An id in a request is a claim, not a right; a component that let any signed-in user name any id would hand every thread to everyone. Both bodies end with `may_see`. For each kind people comment on, give both scripts the query your app already uses to decide who sees the thing, and an arm:

   ```toml
   # in scripts/comments/add/spec.toml and scripts/comments/thread/spec.toml; add "invoices" to read under [effects]
   [query.my_invoice]
   sql = "SELECT id FROM invoices WHERE id = :id AND owner_id = :owner_id"
   args = { id = "int", owner_id = "int" }
   returns = "one?"
   ```

   ```rust
   // in may_see, in both bodies
   "invoice" => Ok(cx.db.my_invoice(id, cx.actor.id)?.is_some()),
   ```

   Then write the examples the component could not: the owner comments and reads, someone else gets `forbidden`.
2. **Put a thread on a page of yours** (below). `comments/thread` is a page of its own for when you want one, and the working example of the four pieces.

## A thread on your own page

On the page that shows the thing (`invoices/show`), in `spec.toml`: add `"comments"` to `read`, add `"comments.subject_id = input.id"` to `watch` (so the page is pushed when a comment arrives), add `comments = "rows:comments"` to `[output]`, and the query, with your kind written in:

```toml
[query.comments]
sql = "SELECT id, user_id, body, created_ms, (user_id = :me) AS mine FROM comments WHERE subject_kind = 'invoice' AND subject_id = :id AND deleted_ms IS NULL ORDER BY id LIMIT 200"
args = { me = "int", id = "int" }
cols = { mine = "bool" }
returns = "many"
```

In `body.rs`: `comments: cx.db.comments(cx.actor.id, input.id)?`. In `view.html`, inside the element that carries `data-live`:

```html
{% for c in comments %}{% include "comment.html" with c %}{% end %}
```

and outside it (a form someone is typing in must not be replaced by a push):

```html
<form method="post" action="/comments">
  <input type="hidden" name="kind" value="invoice">
  <input type="hidden" name="id" value="{{ invoice.id }}">
  <textarea name="body" maxlength="5000" required></textarea>
  <button>Comment</button>
</form>
```

- The page already decides who may see the thing; the comments are read by its own query, so whoever may see the page sees its thread and nobody else does.
- The partial needs the columns `id`, `user_id`, `body`, `created_ms` and `mine`; `kumi check` says so when one is missing.
- A page whose body reads `cx.actor` is rendered per caller. That is what `mine` (the Remove button on one's own comments) costs; drop `mine` from the query and the partial for a page many people watch.

## How it works

- **Live.** A page that watches `comments.subject_id = input.id` is pushed when a comment for that id is added or removed, whatever its kind: a page for `customer` 17 is also woken by a comment on `invoice` 17, renders, and shows the same as before. Kinds seldom share ids that are open at once; if yours do, give each kind a table.
- **Removed comments keep their row** (`deleted_ms`), so a thread can be restored and an audit can read it. No query shows them.
- **Who wrote it** is shown as "user 7": join your users table in the query to show a name.

## What is safe to change

- The partial (it is the look of a comment), the limit of 200, the rate limit, the length of a comment.
- Editing a comment, replies, mentions: more scripts over the same table.
- Notifying the owner of the thing: the `notifications` component's query, in `comments/add`.

Keep: `user_id = :user_id` in `remove` (people remove their own), `deleted_ms IS NULL` in every query that shows comments, `may_see` in `add` and `thread` with an arm per kind and `Ok(false)` for everything else, and `{{ comment.body }}` as it is (a template escapes it; never build HTML from a comment in a body).
