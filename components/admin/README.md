# admin

An admin screen for one table of your app, made for that table when it was added: a list with paging and a search, a row with the form that changes it, and delete with a confirmation, for `role:admin`. The files are yours now: this folder (`components/<name>/`) is the template they were made from, and `components.lock` records the table, the search column and the columns as they were then.

```
kumi add admin --set table=customers --set search=name
kumi add admin --as admin-users --set table=users --set search=email     # a second table: under a name of its own
```

## What was added

For a table `customers`, the shard `admin_customers` (in the template the placeholder is `__table__`):

| Script | Route | What it does |
|---|---|---|
| `admin___table__/list` | `GET /admin/<table>` | Every row, newest first, fifty to a page (`?before=<id>`), or those whose search column holds a text (`?q=`). |
| `admin___table__/show` | `GET /admin/<table>/:id` | One row: every column, and the form for the ones that can be changed here. |
| `admin___table__/update` | `POST /admin/<table>/:id` | Saves the form. |
| `admin___table__/confirm_delete` | `GET /admin/<table>/:id/delete` | Asks first, showing the row. |
| `admin___table__/delete` | `POST /admin/<table>/:id/delete` | Deletes the row, unless a row of another table still points at it. |

No table of its own, nothing in `schema.sql`.

## How the scripts were made

`kumi add` read the table's definition in `schema.sql` and wrote the queries, the inputs and the views column by column:

- **Changed by the form**: columns that hold a plain number or text (`INTEGER`, `BIGINT`, `TEXT`, `VARCHAR`), each as a required or an optional input after its `NOT NULL`.
- **Shown, not changed**: a key to another table (`REFERENCES`), a column with `UNIQUE` or `CHECK`, a generated one. A form cannot know what such a column may hold; add it to `update` yourself with the check it needs.
- **Left out**: columns of any other type (dates, booleans, decimals). Add them to the queries and views by hand.
- **Delete looks first**: for every column of another table that points at this one, `delete` counts the rows that do and refuses while there are any, with a sentence that names the table. So a delete never ends in a database error, and nothing is deleted from under another table.

What `kumi add` printed under "made for" says which columns fell where.

## After adding

1. Link to `/admin/<table>` from your layout, for admins. If your admins have another role than `admin`, change `actor` in the five specs.
2. Read the five scripts once. They are ordinary scripts made from today's columns; a column added to the table later is not in them until you add it.
3. Add examples with rows. The ones that came along need none (an empty list, a row that is not there, a caller who is no admin), because the component cannot know what a valid row of your table looks like. Yours can: a row saved, a row deleted, a row that is still pointed at.

## If `kumi add` refused

- `E058`: a parameter is missing, the table is not in `schema.sql`, it has no integer primary key `id`, or the search column is not a text column of it.
- `E055` with an invariant of your app: the property test changed a column in a way your app's rules forbid (an invoice's `total` that must equal the sum of its lines). That is the check working: such a table is not safely edited by a generic form. Take the template (`kumi add admin --from <a copy of this folder> ...`), remove that column from `update`, and add again.

## What is safe to change

- Which columns the list shows, the page size (`PAGE` with `LIMIT 51`), the texts, the role.
- The search: it looks for the text anywhere in one column, walking the rows newest first through the primary key. For a table of many thousands of rows, give the column an index and search by a range (`col >= :from AND col < :to`).
- Adding validation to `update` (a `one_of`, a `max`, a check in the body with a declared error).
- Removing `delete` and `confirm_delete` for a table whose rows should never be deleted.

Keep: `actor = "role:admin"` (or your own admin role) on all five, the look before a delete, and `id = :id` in every query that changes a row.
