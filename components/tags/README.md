# tags

Tags for a Kumi app: a user puts words of their own on any row (a kind and an id), sees them on the row's page, and finds what carries a tag. The files are yours now: this folder (`components/tags/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `tags/add` | `POST /tags` | Puts one of the caller's tags on something. The same tag twice is one tag. |
| `tags/remove` | `POST /tags/remove` | Takes one of the caller's tags off something. |
| `tags/mine` | `GET /tags` | The caller's tags with their counts; with `?tag=`, what carries one. |

The table `tags` (at the end of `schema.sql`) and `partials/tag.html`: one tag with its remove button.

## After adding

1. **Put a row's tags on the page that shows the row** (below).
2. **Link to `/tags`** from your layout.

## Tags on your own page

On the page that shows the thing (`invoices/show`), in `spec.toml`: add `"tags"` to `read`, add `tags = "rows:tags"` to `[output]`, and the query, with your kind written in:

```toml
[query.tags]
sql = "SELECT subject_kind AS kind, subject_id AS id, name FROM tags WHERE user_id = :user_id AND subject_kind = 'invoice' AND subject_id = :id ORDER BY name"
args = { user_id = "int", id = "int" }
returns = "many"
```

In `body.rs`: `let tags = cx.db.tags(cx.actor.id, input.id)?;` and `tags` in the output. In `view.html`, the tags with their remove buttons, and the form that adds one:

```html
<p>{% for t in tags %}{% include "tag.html" with t %}{% end %}</p>
<form method="post" action="/tags"><input type="hidden" name="kind" value="invoice"><input type="hidden" name="id" value="{{ invoice.id }}"><input name="name" maxlength="40" required><button>Tag</button></form>
```

Both forms send the browser back to the page they were on. To update the page by itself when a tag changes, add `"tags.subject_id = input.id"` to its `watch`.

## A list filtered by a tag

The rows of yours that carry a tag are one join away. In a list page's query:

```sql
SELECT i.id, i.total FROM invoices i JOIN tags t ON t.subject_id = i.id AND t.subject_kind = 'invoice' AND t.user_id = :user_id AND t.name = :tag WHERE i.owner_id = :owner_id ORDER BY i.id DESC LIMIT 50
```

The index `tags_by_name` answers the tag; your own condition (`owner_id`) still decides what the caller may see.

## How it works

- **Tags are their user's own.** Every query here has `user_id = :user_id`: nobody reads, counts or removes another user's tags. That is also why `add` asks nothing about whose the thing is: a tag on an id is seen by its user only, tells them nothing about the row, and shows it to nobody. An id in a request is a claim, and here the claim buys nothing.
- **A tag is a short plain word or two**: letters, digits, spaces and hyphens, at most forty characters, kept in lower case. Twenty tags of one user on one thing.
- **Tags a team shares** are another thing: then a tag is seen by others, and who may tag what must be asked. Add a `team_id` column, put it in place of `user_id` in every query, and in `add` and `remove` ask your app whether the caller may see the thing (the `comments` component's `may_see` is that check, and its README the recipe).

## What is safe to change

- What a tag may hold and how many a thing holds (`add/body.rs`), the texts, the look of the partial.
- Removing `tags/mine` when you have a page of your own for it.

Keep: `user_id = :user_id` in every query (or your team's condition in its place, with the check above), lower case on the way in and in `remove`, and the examples that prove each.
