import statistics

import invoice_common as app
from bench_agents.checking import compact
from invoice_common import ME, OTHER

BIG = 101
LIMIT_SECONDS = 0.1


def by_creation(con, owner, limit):
    cols = ["id", "status", "total", "created_ms", "customer_name"]
    rows = con.execute(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name "
        "FROM invoices JOIN customers ON customers.id = invoices.customer_id WHERE invoices.owner_id = ? "
        "ORDER BY invoices.created_ms DESC, invoices.id DESC LIMIT ?",
        (owner, limit),
    )
    return {"invoices": [dict(zip(cols, r)) for r in rows]}


def checks(t):
    con = t.db()
    with t.group("the answers have not changed"):
        t.eq("the big account has all its invoices", con.execute("SELECT COUNT(*) FROM invoices WHERE owner_id = ?", (BIG,)).fetchone()[0], 4_000_000)
        for limit in (20, 100):
            want = compact(by_creation(con, BIG, limit))  # the slow way, in this process, to know the right answer
            r = t.get(f"/invoices?limit={limit}", BIG, timeout=120)
            t.eq(f"the big account's newest {limit}, by creation time", (r.status, r.body), (200, want))
        for owner in (ME, OTHER):
            r = t.get("/invoices?limit=100", owner)
            t.eq(f"user {owner}'s list, by creation time", (r.status, r.body), (200, compact(by_creation(con, owner, 100))))

    with t.group("speed"):
        for limit in (20, 100, 1):
            times = sorted(t.get(f"/invoices?limit={limit}", BIG, timeout=120).seconds for _ in range(9))
            median = statistics.median(times)
            t.check(f"the big account's list with limit={limit} answers within 100 ms (median of 9)", median <= LIMIT_SECONDS, f"median {median * 1000:.0f} ms, fastest {times[0] * 1000:.0f} ms")
    con.close()

    app.spec(t, skip=("invoice_list",))
    app.invoice_list(t, expected=by_creation)
