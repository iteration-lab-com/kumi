Admins want the tickets in a spreadsheet. Add `GET /reports/tickets.csv`.

It answers `200` with all tickets of the organization as a CSV file, in the order of their ids:

```
id,subject,status,priority,customer_name,assignee_name,created_at
1,Cannot sign in,open,low,Donald North,,1790000600000
```

- The content type is `text/csv` and the answer is a download: `Content-Disposition: attachment; filename="tickets.csv"`.
- The first row has the names of the columns as shown. A ticket without an assignee has an empty cell there.
- Quoting follows RFC 4180: a cell with a comma, a double quote or a line break stands in double quotes, and a double quote in it is doubled. Reading the file gives back exactly the texts that are stored, except for the next point.
- A spreadsheet runs a cell that starts with `=`, `+`, `-` or `@` as a formula. Such a cell gets an apostrophe in front: `=1+1` becomes `'=1+1`.

Only admins may use it. Agents and customers get `403`.
