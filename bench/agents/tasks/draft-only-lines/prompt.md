Once an invoice has been sent, its lines must not change any more. Today a line can be added to any invoice, whatever its status.

Change that: adding a line to an invoice whose status is not `draft` is refused with `409` and `{"error":"not_a_draft"}`, and the invoice stays exactly as it was.

Everything else about adding a line stays as it is. In particular, an invoice that is not the caller's is still `404`, whatever its status, and drafts take lines as before.
