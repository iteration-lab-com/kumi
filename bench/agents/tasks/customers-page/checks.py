import html
import re

import invoice_common as app
from bench_agents.checking import money, table_rows
from invoice_common import ME, OTHER, TRICKY


def expected(con, owner):
    return [
        [name, email, str(count), money(total)]
        for name, email, count, total in con.execute(
            "SELECT customers.name, customers.email, COUNT(invoices.id), COALESCE(SUM(invoices.total), 0) FROM customers "
            "LEFT JOIN invoices ON invoices.customer_id = customers.id WHERE customers.owner_id = ? GROUP BY customers.id ORDER BY customers.name",
            (owner,),
        )
    ]


def customer_rows(page, names):
    """The table rows that are about a customer: those with a cell that is a customer's name."""
    return [row for row in table_rows(page) if any(cell in names for cell in row)]


def page_checks(t, con, owner, count_text):
    r = t.get("/customers", owner, accept="text/html")
    t.eq("status", r.status, 200)
    t.eq("content type", r.type, "text/html")
    want = expected(con, owner)
    every_name = {name for (name,) in con.execute("SELECT name FROM customers")}
    rows = customer_rows(r.text, every_name)
    t.eq("one row per customer of the caller, by name, and nobody else's", [row[0] if row else None for row in rows], [w[0] for w in want])
    wrong = [f"{w} but the row is {row}" for w, row in zip(want, rows) if row[:4] != w]
    t.check("each row has the name, the email, the number of invoices and their sum as money", len(rows) == len(want) and not wrong, "; ".join(wrong[:2]) or f"{len(rows)} rows, expected {len(want)}")
    text = " ".join(html.unescape(re.sub(r"<[^>]*>", " ", r.text)).split())
    t.check(f"the line under the table says `{count_text}`", re.search(rf"(?<![\d,.]){re.escape(count_text)}(?!\w)", text) is not None, f"`{count_text}` is not on the page")
    return r


def checks(t):
    con = t.db()
    with t.group("user 1"):
        r = page_checks(t, con, ME, "11 customers")
        t.check("names are HTML-escaped", TRICKY not in r.text and "<1>" not in r.text and "Aardvark & Sons" not in r.text, "the page contains a raw name")
        t.check("the customer without invoices shows 0 and 0.00", ["Aardvark & Sons", "aardvark@example.com", "0", "0.00"] in [row[:4] for row in table_rows(r.text)], "no such row")
        t.check("the page uses the layout", "<title>" in r.text.lower() and "<main" in r.text.lower(), "no <title> or <main> on the page")
    with t.group("user 2"):
        page_checks(t, con, OTHER, "10 customers")
    with t.group("a user with one customer"):
        r = page_checks(t, con, 101, "1 customer")
        t.check("it does not say `1 customers`", "1 customers" not in html.unescape(r.text), "the page says `1 customers`")
    with t.group("after a change"):
        t.post("/invoices/3/lines", ME, {"description": "More", "quantity": 1, "unit_price": 123456})
        page_checks(t, con, ME, "11 customers")
    con.close()
    t.eq("signed out", t.get("/customers", accept="text/html").status, 401)

    app.spec(t)
