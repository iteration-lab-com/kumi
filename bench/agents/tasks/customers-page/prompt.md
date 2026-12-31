Users want an overview of their customers.

Add a page at `GET /customers`, in the same layout as the invoice page. It has a table with one row per customer of the caller, ordered by the customer's name, and four cells in each row:

1. the customer's name
2. their email
3. how many invoices they have
4. the sum of those invoices' totals, as money (`1,234.50`, as on the invoice page)

A customer with no invoices is listed too, with `0` and `0.00`.

Under the table, one line says how many customers there are: `11 customers`, or `1 customer` when there is exactly one.

Only the caller's own customers are on the page. A caller who is not signed in gets `401`.
