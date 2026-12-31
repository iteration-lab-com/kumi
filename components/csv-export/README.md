# csv-export

A CSV download of one table of a Kumi app: the caller's own rows, every column, as one file a link points at, quoted as CSV is, and safe to open in a spreadsheet. Made for the table you named when you added it. The files are yours now: this folder (`components/csv-export/`, or the name you gave with `--as`) is only the copy they were made from.

```
kumi add csv-export --set table=customers --set owner=owner_id
kumi add csv-export --as csv-invoices --set table=invoices --set owner=owner_id
```

## What was added

| Script | Route | What it does |
|---|---|---|
| `export___table__/rows` | `GET /export/__table__.csv` | Answers the file: the caller's rows, oldest first, with a first line of column names. A script that answers a file (`[output] file`): no page, no JSON. |

No table, no page and no file under `static/` is added.

## After adding

1. **Link to `/export/<table>.csv`** from the page that lists the table: `<a href="/export/<table>.csv">Download as CSV</a>`. Following the link saves the file; a visitor who is not signed in is sent to sign in.
2. **Write the example the component could not.** It does not know your table's columns, so none of its examples has a row of it. In `scripts/export_<table>/rows/spec.toml`: seed one row of the caller with a comma, a quote and a line break in a text column and one that begins with `=`, and say what the file must contain:

```toml
[[example]]
name = "a comma is quoted and a formula is made text"
seed = "INSERT INTO customers (id, owner_id, name) VALUES (1, 1, 'Comma, Inc'), (2, 1, '=1+1'), (3, 2, 'not mine')"
ok = {}
file_text_contains = ["1,1,\"Comma, Inc\"\r\n", "2,1,'=1+1\r\n"]
```

## How it works

- **One answer, and the answer is the file.** The script's spec says `file = { types = ["text/csv"], max_bytes = 20000000 }` under `[output]`, and its body ends in `FileAnswer::csv("<table>.csv", csv)`. The server sends it as a download (`Content-Disposition: attachment`), as `text/csv; charset=utf-8`, with a mark in front that tells Excel the text is UTF-8. A program gets the same bytes with a plain `GET`; a generated client's call returns them with the name and the type (`kumi docs download`).
- **Only the caller's rows**: `<owner> = :owner` in the query. For an export of everything for admins: `actor = "role:admin"` and the condition out of the query.
- **Every column, as text, in the table's order**, with `id` first and a first line of column names. A NULL is an empty cell.
- **CSV as RFC 4180 has it, and no cell a formula.** The rows are written with `Csv`, which is part of kumi: cells separated by commas, lines ended by CR LF, a cell with a comma, a quote, a line break or a space at either end in quotes, a quote inside written twice. A cell that begins with `=`, `+`, `-`, `@`, a tab or a carriage return is run as a formula by Excel, LibreOffice and Google Sheets, and a formula in an exported file can read the other cells and send them somewhere: any text one of your users typed (a customer's name) can be one. Such a cell gets an apostrophe in front, which makes it text. A plain negative number (`-5`, `-0.25`) is left alone.
- **The file is built in memory, in one call.** At most 50,000 rows (`ROWS` in the body, one less than the query's `LIMIT`) and 20 MB (`max_bytes`): a caller with more rows gets the error `invalid` with a line that says so, and a file over `max_bytes` is not sent (`500`, the reason in the server's log). See below for larger tables.
- **The columns are the table's as it was when this was added.** A column you add later is yours to add: one line in the query, one in `[query.rows.cols]`, two in the body.

## A table too large for one file

One answer holds the whole file while the caller waits, inside the call's transaction. For a table beyond what that should hold, make the file once and hand it out afterwards:

1. A job (`kind = "job"`, `files = true` under `[effects]`) builds the same `Csv` and keeps it: `let id = cx.files.keep_text("<table>.csv", "text/csv", csv.text().to_string())?;`, then stores the id in a row of yours (an `exports` table: owner, file id, when).
2. An action queues the job for the caller; a page lists their exports.
3. A page answers the file to its owner: `[output] file = { types = ["text/csv"], max_bytes = 1 }` and `Ok(Output { file: FileAnswer::kept(id) })`. A kept file is sent from the file store piece by piece and is not held to `max_bytes`.

This component does not bring those scripts: what an export row should be is your app's. `kumi docs download` and `kumi docs job` have the pieces.

## What is safe to change

- Which columns, and their order (the query, `cols`, the line of names and the row line: keep the four in step); the file's name (the first argument of `FileAnswer::csv`); how many rows a file holds (`ROWS`, the `LIMIT` and `max_bytes`, together); the limit.
- A filter (`?since=`): an input and a condition in the query.

Keep: the comparison with the caller in the query, and every cell written through `Csv` (both the quoting and the apostrophe: an export without the second is a way to attack whoever opens the file).

## Coming from version 1

Version 1 answered JSON in pieces of five hundred rows that a script in the browser joined (`static/export_<table>.js`, a page with a Download button at `/export/<table>`), because a script could not answer a file then. `kumi component update csv-export` brings version 2: the spec and the body are replaced, `view.html` and the file under `static/` go. If you followed step 2 above in version 1, your spec has an example of your own, so the update stops (`E056`) and writes the three versions side by side under `.kumi/component-update/`. Take upstream's spec, write your example again in the new form (`ok = {}` and `file_text_contains` instead of `ok = { csv = ... }`), and update again with `--keep scripts/export_<table>/rows/spec.toml`. Then change your link from `/export/<table>` to `/export/<table>.csv`: the old address is gone.
