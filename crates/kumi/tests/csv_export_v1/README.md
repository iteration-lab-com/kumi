# csv-export

A CSV download of one table of a Kumi app: the caller's own rows, every column, quoted as CSV is, and safe to open in a spreadsheet. Made for the table you named when you added it. The files are yours now: this folder (`components/csv-export/`, or the name you gave with `--as`) is only the copy they were made from.

```
kumi add csv-export --set table=customers --set owner=owner_id
kumi add csv-export --as csv-invoices --set table=invoices --set owner=owner_id
```

## What was added

| Script | Route | What it does |
|---|---|---|
| `export___table__/rows` | `GET /export/__table__` | As a page: the Download button. Asked for JSON: one piece of the file (`csv`), how many rows it holds (`rows`), and the id the next piece begins after (`next`). |

`static/export_<table>.js` puts the pieces together in the browser and hands it one file. No table is added.

## After adding

1. **Link to `/export/<table>`** from the page that lists the table.
2. **Write the example the component could not.** It does not know your table's columns, so none of its examples has a row of it. In `scripts/export_<table>/rows/spec.toml`: seed one row of the caller with a comma, a quote and a line break in a text column and one that begins with `=`, and say what `csv` must be (the test of this component does exactly that for the example app).

## How it works

- **In pieces, not as one answer.** A script answers a page or JSON; it cannot answer a file. So the file comes as JSON in pieces of five hundred rows, each walked through the primary key (`id > :after`), and the browser's script joins them. No request reads the table whole or runs long, and a table of any size exports. A program does the same: `GET /export/<table>` with `Accept: application/json`, then `?after=<next>` until there is no `next`.
- **Only the caller's rows**: `<owner> = :owner` in the query. For an export of everything for admins: `actor = "role:admin"` and the condition out of the query.
- **Every column, as text, in the table's order**, with `id` first and a first line of column names. A NULL is an empty cell.
- **CSV as RFC 4180 has it**: cells separated by commas, lines ended by CR LF, a cell with a comma, a quote, a line break or a space at either end in quotes, a quote inside written twice. The browser's script puts a byte-order mark in front, which is what tells Excel the file is UTF-8.
- **No cell is a formula.** A cell that begins with `=`, `+`, `-`, `@`, a tab or a carriage return is run as a formula by Excel, LibreOffice and Google Sheets, and a formula in an exported file can read the other cells and send them somewhere: any text one of your users typed (a customer's name) can be one. Such a cell gets an apostrophe in front, which makes it text. A plain negative number (`-5`, `-0.25`) is left alone. This is done on the server, in `cell` in the body, so a program that fetches the pieces gets the same safe text.
- **The columns are the table's as it was when this was added.** A column you add later is yours to add: one line in the query, one in `[query.piece.cols]`, two in the body.

## What is safe to change

- Which columns, and their order (the query, `cols`, the header line and the row line: keep the four in step); the file's name (`data-csv-name` in the view); how many rows a piece holds (`PIECE` and the `LIMIT`, together); the limit.
- A filter (`?since=`): an input and a condition in the query.

Keep: the comparison with the caller in the query, `cell` as it is (both the quoting and the apostrophe: an export without the second is a way to attack whoever opens the file), and paging by `id`.
