import csv
import io

import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER, NEW_ADMIN, OTHER_ADMIN, get

HEADER = ["id", "subject", "status", "priority", "customer_name", "assignee_name", "created_at"]


def expected(t, org):
    safe = lambda v: "" if v is None else "'" + v if isinstance(v, str) and v[:1] in "=+-@" and v else str(v)  # noqa: E731
    rows = t.rows(
        "SELECT tickets.id, subject, status, priority, customers.name, assignees.name, created_at FROM tickets JOIN users customers ON customers.id = customer_id "
        "LEFT JOIN users assignees ON assignees.id = assignee_id WHERE tickets.org_id = ? ORDER BY tickets.id", (org,))
    return [HEADER] + [[safe(v) for v in row] for row in rows]


def parsed(r):
    return list(csv.reader(io.StringIO(r.body.decode("utf-8-sig"), newline=""), strict=True))


def checks(t):
    with t.group("export"):
        r = get(t, "/reports/tickets.csv", ADMIN, accept="text/csv")
        t.eq("status and type", (r.status, r.type), (200, "text/csv"))
        how = r.headers.get("content-disposition", "")
        t.check("is a download named tickets.csv", how.lower().startswith("attachment") and "tickets.csv" in how, how)
        got, want = parsed(r), expected(t, 1)
        t.eq("the names of the columns", got[0], HEADER)
        t.eq("one row per ticket, in order", [row[0] for row in got], [row[0] for row in want])
        for ticket_id, what in ((11, "a comma and quotes"), (12, "a line break"), (13, "a formula"), (14, "a cell that starts with a plus"), (15, "a cell that starts with an at sign"), (16, "a minus in the middle"), (30, "markup and letters outside ASCII")):
            t.eq(f"{what}", got[ticket_id], want[ticket_id])
        t.eq("everything", got, want)
        t.eq("another organization's file", parsed(get(t, "/reports/tickets.csv", OTHER_ADMIN, accept="text/csv")), expected(t, 2))
        t.eq("an organization without tickets gets the header", parsed(get(t, "/reports/tickets.csv", NEW_ADMIN, accept="text/csv")), [HEADER])

    with t.group("refusals"):
        app.refuses_callers(t, "GET", "/reports/tickets.csv", forbidden=(AGENT, CUSTOMER))

    app.spec(t)
