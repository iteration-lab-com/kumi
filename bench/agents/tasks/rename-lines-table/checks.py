import invoice_common as app


def seeded(line):
    """The row the shared seed gives this line id (three lines per invoice)."""
    invoice, k = (line - 1) // 3 + 1, (line - 1) % 3 + 1
    return (line, invoice, f"Item {k} of invoice {invoice}", 1 + line % 5, 1000 + (line % 97) * 100)


def checks(t):
    with t.group("the database"):
        tables = t.tables()
        t.check("has a table invoice_lines", "invoice_lines" in tables, f"tables: {sorted(tables)}")
        t.check("has no table lines any more", "lines" not in tables, "the table lines is still there")
        t.eq("every line is in it", t.value("SELECT COUNT(*) FROM invoice_lines"), 30000)
        t.eq("with what it held", t.rows("SELECT id, invoice_id, description, quantity, unit_price FROM invoice_lines WHERE id IN (1, 15000, 30000) ORDER BY id"), [seeded(1), seeded(15000), seeded(30000)])
        t.eq("the sum of all lines is what it was", t.value("SELECT SUM(quantity * unit_price) FROM invoice_lines"), t.value("SELECT SUM(total) FROM invoices"))
        plan = " ".join(str(row[-1]) for row in t.rows("EXPLAIN QUERY PLAN SELECT id FROM invoice_lines WHERE invoice_id = 5"))
        t.check("the lines of an invoice are still found through an index", "INDEX" in plan.upper(), f"the plan is: {plan}")
        t.check("a line still points at its invoice (the foreign key)", any(row[2] == "invoices" for row in t.rows("PRAGMA foreign_key_list(invoice_lines)")), "invoice_lines has no foreign key to invoices")
    app.spec(t)
