# search

Full-text search over one table of a Kumi app: a page that finds the caller's own rows by the words of a text column, whole words and beginnings of words. Made for the table you named when you added it. The files are yours now: this folder (`components/search/`, or the name you gave with `--as`) is only the copy they were made from.

```
kumi add search --set table=customers --set field=name --set owner=owner_id
kumi add search --as search-invoices --set table=invoices --set field=note --set owner=owner_id
```

## What was added

| Script | Route | What it does |
|---|---|---|
| `search___table__/find` | `GET /search/__table__?q=…` | The form and the hits: the caller's rows whose text holds every word given. |
| `search___table__/sync` | a job, every minute | SQLite only: brings the full-text table in step with your table. |

`partials/search_<table>.html` is one hit as HTML (a link to `/<table>/<id>`: change it to where your app shows the row).

- **On SQLite**: the table `<table>_search`, a full-text table (FTS5) that holds a copy of the text under each row's id.
- **On PostgreSQL**: no table, an index on yours: `CREATE INDEX <table>_search ON <table> USING GIN (to_tsvector('simple', <field>))`. The database keeps it in step, so the `sync` job there does nothing and may be deleted.

## After adding

1. **Link to `/search/<table>`**, or put the form of `find/view.html` where people look for things.
2. **Write the examples the component could not.** It does not know your table's other columns, so none of its examples has a row of your table. In `scripts/search_<table>/find/spec.toml`: one search that finds a row of the caller, and one that does not find someone else's row with the same words. On SQLite seed the full-text table too (`INSERT INTO <table>_search (rowid, <field>) VALUES (1, '...')`), as the job would.
3. **On SQLite, decide how fresh it must be** (below).

## Found within a minute, or at once

On SQLite the full-text table is a second table, and something has to tell it what changed. As copied, that is the job `search_<table>/sync`, every minute: it forgets rows that are gone or whose text changed and takes in the ones it does not hold. A new row is found within a minute. Each run reads both tables once, which is nothing for thousands of rows and worth a thought for millions.

**Found at once**: let the scripts that change the table say so. In each script that inserts, changes or deletes rows of the table, add `jobs = ["search_<table>/sync"]` under `[effects]` and, after the write, one line:

```rust
    cx.jobs.search_customers_sync(0);
```

The job is queued in the script's own transaction and runs a moment after it commits.

Why not triggers on your table, which would keep the two in step inside every write? Because `kumi check` holds every script to the tables it declares, and a trigger writes the full-text table from *your* scripts: each of them would have to declare a table it never names. If you want that (it is the tightest way), add the three triggers to `schema.sql` and `"<table>_search"` to `write` in each script `kumi check` then names; the job can go.

## How it works

- **Only the caller's rows.** The words are answered by the index, and every hit's row is compared with the caller (`<owner> = :owner`): a search never shows a row that is not theirs, whatever the index holds. For a table everybody may read, take the comparison out of the query; for one shared by a team, compare the team instead.
- **What a caller types is never a query language.** The body takes the letters and digits of each word and builds the query itself (on SQLite `"north"* "trad"*`, on PostgreSQL `north:* & trad:*`): quotes, stars, brackets and operators in the input are separators, not syntax, and cannot make the database refuse the query.
- **Every word must be there, each as a beginning**: `nor tra` finds "Northwind Traders". Twenty hits, the best first on SQLite (`rank`), the newest first on PostgreSQL.
- **The checker's scan rule is met without an exception**: the search query is answered by the index on both databases, and has no `allow_scan`. The three queries of the SQLite job do read whole tables, say so (`allow_scan = true`), and run from a job, not from a request.
- **`simple` on PostgreSQL**: words as they are, no stemming, the same in every language. Change both the index and the query to `'english'` (or another configuration) together if you want stemming.

## What is safe to change

- What a hit shows (the partial; add columns to the query), how many (`LIMIT 20`), how many words (`WORDS`), the order.
- Searching more than one column: on SQLite add it to the full-text table (`fts5(name, note)`, with a migration that makes the table anew) and to the three queries of `sync`; on PostgreSQL to the expression of the index and of the query, both.
- How often the job runs (`schedule`).

Keep: the comparison with the caller in `find`, the body's own building of the query (never hand `q` to `MATCH` or `to_tsquery` as it is), and no `allow_scan` on `find`.
