import invoice_common as app
from invoice_common import ME, OTHER


def ids(r):
    return [i.get("id") for i in r.get("invoices", default=[])]


def checks(t):
    with t.group("the report"):
        t.eq("the three new invoices are on top", ids(t.get("/invoices?limit=5", ME)), [10003, 10002, 10001, 100, 99])
        t.eq("with a limit of 1 the newest is the one returned", ids(t.get("/invoices?limit=1", ME)), [10003])
        t.eq("the whole list is newest first", ids(t.get("/invoices?limit=100", ME)), [10003, 10002, 10001] + list(range(100, 3, -1)))
        t.eq("another user's list is newest first too", ids(t.get("/invoices?limit=4", OTHER)), [10005, 10004, 200, 199])
    app.spec(t)
