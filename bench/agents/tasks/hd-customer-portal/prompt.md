Customers should get a page of their own. Add `GET /portal/tickets`, an HTML page with all tickets the signed-in customer wrote, newest first (`id` descending).

The page has one table with a header row and then one row per ticket, with these cells in this order:

1. the ticket's number, as `#12`
2. its subject
3. its status
4. its priority
5. the text of its latest reply (the one with the highest `created_at`, then the highest `id`), or `–` when it has none

Internal notes are never shown to customers. They do not count as replies here: when the newest entry of a ticket is an internal note, the page shows the latest reply before it.

Rules:

- Only customers may see the page: agents and admins get `403`, signed-out callers `401`.
- A customer without tickets gets the page with no rows below the header.
