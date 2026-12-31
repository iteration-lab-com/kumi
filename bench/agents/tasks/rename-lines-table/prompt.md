Some housekeeping before we add credit notes, which will have lines of their own.

The table that holds the lines of invoices is called `lines`. It should be called `invoice_lines`. Rename it everywhere: in the code, the schema, the tests, and in the database that is already running, with every line that is in it.

Nothing the app does may change: every endpoint answers exactly as it does today.
