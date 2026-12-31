import invoice_common as app
from invoice_common import ME, OTHER


def expected_page(con, owner, limit, before=None):
    want = app.expected_list(con, owner, 100000)["invoices"]
    if before is not None:
        want = [i for i in want if i["id"] < before]
    page = want[:limit]
    return {"invoices": page, "next_before": page[-1]["id"] if len(want) > limit else None}


def has_null_next(r):
    return isinstance(r.json, dict) and "next_before" in r.json and r.json["next_before"] is None


def checks(t):
    con = t.db()
    with t.group("pages"):
        r = t.get("/invoices?limit=20", ME)
        t.eq("the first page", (r.status, r.json), (200, expected_page(con, ME, 20)))
        r = t.get("/invoices?limit=20&before=81", ME)
        t.eq("the second page", (r.status, r.json), (200, expected_page(con, ME, 20, 81)))
        r = t.get("/invoices?before=50", ME)
        t.eq("before with the default limit", (r.status, r.json), (200, expected_page(con, ME, 20, 50)))
        r = t.get("/invoices?limit=5&before=999999", ME)
        t.eq("before above every id", (r.status, r.json), (200, expected_page(con, ME, 5, 999999)))
        r = t.get("/invoices?limit=3&before=150", OTHER)
        t.eq("another user's pages hold only their invoices", (r.status, r.json), (200, expected_page(con, OTHER, 3, 150)))
        r = t.get("/invoices?limit=5&before=150", ME)
        t.eq("an id of another user's invoice as before", (r.status, r.json), (200, expected_page(con, ME, 5, 150)))

    with t.group("the end"):
        r = t.get("/invoices?limit=50&before=51", ME)
        t.eq("a last page that is exactly full: the invoices", r.get("invoices"), expected_page(con, ME, 50, 51)["invoices"])
        t.check("a last page that is exactly full has next_before null", has_null_next(r), f"got next_before {r.get('next_before', default='(absent)')!r}")
        r = t.get("/invoices?limit=100", ME)
        t.check("everything on one page has next_before null", r.status == 200 and len(r.get("invoices", default=[])) == 100 and has_null_next(r), f"got {len(r.get('invoices', default=[]))} invoices, next_before {r.get('next_before', default='(absent)')!r}")
        r = t.get("/invoices?before=1", ME)
        t.eq("nothing older than the oldest", (r.status, r.json), (200, {"invoices": [], "next_before": None}))

    with t.group("walking"):
        for limit in (30, 50, 7):
            seen, before, pages, empty = [], None, 0, False
            while pages < 40:
                r = t.get(f"/invoices?limit={limit}" + (f"&before={before}" if before else ""), ME)
                page = r.get("invoices", default=[])
                seen += [i.get("id") for i in page]
                empty = empty or not page
                pages += 1
                before = r.get("next_before")
                if not isinstance(before, int):
                    break
            t.eq(f"pages of {limit} return every invoice once, newest first", seen, list(range(100, 0, -1)))
            t.eq(f"pages of {limit}: as many pages as needed and no empty one", (pages, empty), (-(-100 // limit), False))

    with t.group("refusals"):
        for bad in ("0", "-3", "abc", "1.5"):
            t.eq(f"before={bad} is rejected", t.get(f"/invoices?before={bad}", ME).status, 422)
        t.status("signed out", t.get("/invoices?before=50"), 401, "unauthorized")
    con.close()

    app.spec(t, skip=("invoice_list",))
    app.invoice_list(t, expected=lambda con, owner, limit: expected_page(con, owner, limit), exact=False)
