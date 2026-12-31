"""What the tasks of the helpdesk app share: who calls, the rows every task adds to the seed, and
the checks that the app still does what app/SPEC.md says.

Hidden from agents, like everything in bench/agents.
"""

import html
import time
from collections import namedtuple
from contextlib import contextmanager

Who = namedtuple("Who", "id role org")

# Organization o has the users 20(o-1)+1 .. 20o (an admin, four agents, fifteen customers) and the tickets 400(o-1)+1 .. 400o.
ADMIN, AGENT, AGENT_B = Who(1, "admin", 1), Who(2, "agent", 1), Who(3, "agent", 1)
CUSTOMER, CUSTOMER_B = Who(6, "customer", 1), Who(7, "customer", 1)
OTHER_ADMIN, OTHER_AGENT, OTHER_CUSTOMER = Who(21, "admin", 2), Who(22, "agent", 2), Who(26, "customer", 2)
NEW_ADMIN = Who(101, "admin", 6)  # the only user of an organization without tickets
STRANGER = Who(2, "auditor", 1)  # a role the app does not know

TRICKY_NAME = 'Customer <6> & "Co"'
TRICKY_SUBJECT = 'Printer <b>jams</b> & "beeps"'
TRICKY_TICKET = 30  # of CUSTOMER, assigned to AGENT_B
MISSING = 999_999
SKEW = 5_000  # milliseconds a stored time may lie outside the request that stored it


def seed(con):
    """Rows on top of the shared seed, for every task: a name and a subject that need escaping."""
    con.execute("UPDATE users SET name = ? WHERE id = ?", (TRICKY_NAME, CUSTOMER.id))
    con.execute("UPDATE tickets SET subject = ? WHERE id = ?", (TRICKY_SUBJECT, TRICKY_TICKET))
    con.commit()


# ---- making requests


def call(t, method, path, who=None, body=None, **kw):
    """One request by `who` (None: signed out)."""
    return t.request(method, path, who.id if who else None, role=who.role if who else "", json_body=body, **kw)


def get(t, path, who=None, **kw):
    return call(t, "GET", path, who, **kw)


def post(t, path, who=None, body=None, **kw):
    return call(t, "POST", path, who, body, **kw)


def page(t, path, who=None):
    return get(t, path, who, accept="text/html")


# ---- looking at the database


def find(t, where, args=(), order="id"):
    """The first ticket the condition finds, as its id: tasks pick their tickets by what they need, not by number."""
    found = t.value(f"SELECT id FROM tickets WHERE {where} ORDER BY {order} LIMIT 1", args)
    if found is None:
        raise LookupError(f"the seed has no ticket where {where}")
    return found


def some(t, where, count, args=()):
    found = [i for (i,) in t.rows(f"SELECT id FROM tickets WHERE {where} ORDER BY id LIMIT {count}", args)]
    if len(found) < count:
        raise LookupError(f"the seed has {len(found)} tickets where {where}, not {count}")
    return found


def ticket(t, ticket_id):
    cols = ["org_id", "customer_id", "assignee_id", "subject", "body", "status", "priority", "created_at", "updated_at"]
    return dict(zip(cols, t.rows(f"SELECT {', '.join(cols)} FROM tickets WHERE id = ?", (ticket_id,))[0]))


CONTENT = {
    "tickets": "id, org_id, customer_id, assignee_id, subject, body, status, priority, created_at, updated_at",
    "replies": "id, ticket_id, author_id, body, internal, created_at",
    "tags": "id, org_id, name",
    "ticket_tags": "ticket_id, tag_id",
    "canned_responses": "id, org_id, title, body",
}


def content(t, skip=None):
    """Every row the app can change, ticket `skip` left out."""
    out = {}
    for table, cols in CONTENT.items():
        where = {"tickets": "WHERE id != ?", "replies": "WHERE ticket_id != ?", "ticket_tags": "WHERE ticket_id != ?"}.get(table) if skip is not None else None
        out[table] = t.rows(f"SELECT {cols} FROM {table} {where or ''} ORDER BY 1, 2", (skip,) if where else ())
    return out


def differences(before, after):
    return {table: (sorted(set(before[table]) - set(after[table]), key=repr)[:2], sorted(set(after[table]) - set(before[table]), key=repr)[:2]) for table in before if before[table] != after[table]}


@contextmanager
def nothing_changes(t, name="the refused requests changed nothing", skip=None):
    before = content(t, skip)
    yield
    diff = differences(before, content(t, skip))
    t.check(name, not diff, f"(rows gone, rows new) per table: {diff}")


class Clock:
    """The time of a request, to compare a stored time with."""

    def __enter__(self):
        self.start = int(time.time() * 1000)
        return self

    def __exit__(self, *exc):
        self.end = int(time.time() * 1000)

    def holds(self, stored):
        return isinstance(stored, int) and self.start - SKEW <= stored <= self.end + SKEW


# ---- refusals every endpoint has


def refuses_callers(t, method, path, body=None, forbidden=(CUSTOMER,), **kw):
    """Signed out is 401, and these callers, as well as a role nobody knows, get 403."""
    t.status("signed out", call(t, method, path, None, body, **kw), 401, "unauthorized")
    for who in forbidden:
        t.status(f"a caller with the role {who.role} is forbidden", call(t, method, path, who, body, **kw), 403, "forbidden")
    t.status("a role the app does not know is forbidden", call(t, method, path, STRANGER, body, **kw), 403, "forbidden")


def not_found(t, what, response):
    t.status(f"{what} is not found", response, 404, "not_found")


def invalid(t, what, response):
    t.status(f"{what} is rejected", response, 422, "invalid")


# ---- the spec

LISTED = """SELECT tickets.id, tickets.subject, tickets.status, tickets.priority, customers.name, assignees.name, tickets.created_at
  FROM tickets JOIN users customers ON customers.id = tickets.customer_id LEFT JOIN users assignees ON assignees.id = tickets.assignee_id"""


def listed(t, where, args=(), order="tickets.id DESC", limit=1000):
    """Tickets as `GET /tickets` lists them."""
    cols = ["id", "subject", "status", "priority", "customer_name", "assignee_name", "created_at"]
    return [dict(zip(cols, row)) for row in t.rows(f"{LISTED} WHERE {where} ORDER BY {order} LIMIT {limit}", args)]


def expected_ticket(t, ticket_id, notes=True):
    cols = ["id", "subject", "body", "status", "priority", "customer_id", "customer_name", "assignee_id", "assignee_name", "created_at", "updated_at"]
    row = t.rows(
        "SELECT tickets.id, tickets.subject, tickets.body, tickets.status, tickets.priority, customer_id, customers.name, assignee_id, assignees.name, tickets.created_at, tickets.updated_at "
        "FROM tickets JOIN users customers ON customers.id = customer_id LEFT JOIN users assignees ON assignees.id = assignee_id WHERE tickets.id = ?",
        (ticket_id,),
    )[0]
    replies = t.rows(
        "SELECT replies.id, author_id, users.name, body, internal, created_at FROM replies JOIN users ON users.id = author_id WHERE ticket_id = ? AND (? OR NOT internal) ORDER BY created_at, replies.id",
        (ticket_id, notes),
    )
    return {"ticket": dict(zip(cols, row)), "replies": [{"id": r[0], "author_id": r[1], "author_name": r[2], "body": r[3], "internal": bool(r[4]), "created_at": r[5]} for r in replies]}


def ping(t):
    with t.group("spec 1 ping"):
        r = t.get("/ping")
        t.eq("answers without a caller", (r.status, r.json), (200, {"ok": True}))


def ticket_list(t):
    with t.group("spec 2 list"):
        for who, where, arg in ((AGENT, "tickets.org_id = ?", 1), (ADMIN, "tickets.org_id = ?", 1), (CUSTOMER, "customer_id = ?", CUSTOMER.id), (OTHER_AGENT, "tickets.org_id = ?", 2)):
            for query, extra, limit in (("", "", 20), ("?limit=3", "", 3), ("?status=pending&limit=100", " AND status = 'pending'", 100)):
                r = get(t, f"/tickets{query}", who)
                t.eq(f"list{query} of {who.role} {who.id}", (r.status, r.json), (200, {"tickets": listed(t, where + extra, (arg,), limit=limit)}))
        for bad in ("limit=0", "limit=101", "limit=abc", "status=lost"):
            invalid(t, bad, get(t, f"/tickets?{bad}", AGENT))
        refuses_callers(t, "GET", "/tickets", forbidden=())


def ticket_json(t):
    with t.group("spec 3 ticket as JSON"):
        for ticket_id in (2, 30, 100):  # 30 and 100 are CUSTOMER's; the second reply of an even ticket is an internal note
            r = get(t, f"/tickets/{ticket_id}", AGENT)
            t.eq(f"ticket {ticket_id} for an agent", (r.status, r.json), (200, expected_ticket(t, ticket_id)))
        r = get(t, "/tickets/30", CUSTOMER)
        t.eq("ticket 30 for its customer, without the notes", (r.status, r.json), (200, expected_ticket(t, 30, notes=False)))
        not_found(t, "another customer's ticket", get(t, "/tickets/30", CUSTOMER_B))
        not_found(t, "another organization's ticket", get(t, "/tickets/30", OTHER_ADMIN))
        not_found(t, "a ticket that does not exist", get(t, f"/tickets/{MISSING}", AGENT))
        t.status("signed out", get(t, "/tickets/30"), 401, "unauthorized")


def ticket_page(t):
    with t.group("spec 3 ticket as a page"):
        want = expected_ticket(t, 30)
        r = page(t, "/tickets/30", AGENT)
        t.eq("status and type", (r.status, r.type), (200, "text/html"))
        t.check("names and subjects are HTML-escaped", "<6>" not in r.text and "<b>jams" not in r.text, "the page contains raw markup of a name or subject")
        text = html.unescape(r.text)
        needles = [want["ticket"][k] for k in ("subject", "body", "status", "priority", "customer_name", "assignee_name")] + [x[k] for x in want["replies"] for k in ("author_name", "body")]
        missing = [n for n in needles if n not in text]
        t.check("shows the ticket, its people and every reply", not missing, f"not on the page: {missing}")
        note = next(x["body"] for x in want["replies"] if x["internal"])
        own = page(t, "/tickets/30", CUSTOMER)
        t.check("the customer's page has no internal note", own.status == 200 and note not in html.unescape(own.text), f"got {own.status}")
        t.eq("another customer's page", page(t, "/tickets/30", CUSTOMER_B).status, 404)


def create_ticket(t):
    with t.group("spec 4 a new ticket"):
        with Clock() as clock:
            r = post(t, "/tickets", CUSTOMER_B, {"subject": "  Verify <b> ticket ", "body": " It does not work. ", "priority": "high"})
        new = r.get("id")
        t.eq("answers 201 with the ticket", (r.status, r.json), (201, {"id": new, "status": "open", "priority": "high"}))
        row = ticket(t, new)
        t.eq("is stored trimmed, open, unassigned, in the caller's organization", {k: row[k] for k in ("org_id", "customer_id", "assignee_id", "subject", "body", "status", "priority")},
             {"org_id": 1, "customer_id": CUSTOMER_B.id, "assignee_id": None, "subject": "Verify <b> ticket", "body": "It does not work.", "status": "open", "priority": "high"})
        t.check("has the time of the request", clock.holds(row["created_at"]) and clock.holds(row["updated_at"]), f"{row['created_at']}, {row['updated_at']}")
        t.eq("the priority is normal unless given", post(t, "/tickets", CUSTOMER_B, {"subject": "x" * 200, "body": "x"}).get("priority"), "normal")
        with nothing_changes(t):
            for what, body in (("a blank subject", {"subject": "  ", "body": "x"}), ("a subject of 201 characters", {"subject": "x" * 201, "body": "x"}), ("a missing body", {"subject": "x"}), ("an unknown priority", {"subject": "x", "body": "x", "priority": "asap"})):
                invalid(t, what, post(t, "/tickets", CUSTOMER_B, body))
            refuses_callers(t, "POST", "/tickets", {"subject": "x", "body": "x"}, forbidden=(AGENT, ADMIN))


def add_reply(t):
    with t.group("spec 5 a new reply"):
        mine = find(t, "customer_id = ? AND status = 'open'", (CUSTOMER_B.id,))
        closed = find(t, "customer_id = ? AND status = 'closed'", (CUSTOMER_B.id,))
        with Clock() as clock:
            r = post(t, f"/tickets/{mine}/replies", CUSTOMER_B, {"body": "  Verify reply "})
        new = r.get("id")
        t.eq("answers 201 with the reply", (r.status, r.json), (201, {"id": new, "ticket_id": mine, "internal": False}))
        t.eq("is stored trimmed", t.rows("SELECT ticket_id, author_id, body, internal FROM replies WHERE id = ?", (new,)), [(mine, CUSTOMER_B.id, "Verify reply", 0)])
        t.check("moves the ticket's updated_at", clock.holds(ticket(t, mine)["updated_at"]), ticket(t, mine)["updated_at"])
        r = post(t, f"/tickets/{mine}/replies", AGENT, {"body": "Verify note", "internal": True})
        t.eq("an agent can leave a note", (r.status, r.get("internal")), (201, True))
        with nothing_changes(t):
            t.status("a customer cannot leave a note", post(t, f"/tickets/{mine}/replies", CUSTOMER_B, {"body": "x", "internal": True}), 403, "forbidden")
            t.status("a closed ticket takes no reply", post(t, f"/tickets/{closed}/replies", CUSTOMER_B, {"body": "x"}), 409, "ticket_closed")
            not_found(t, "another customer's ticket", post(t, f"/tickets/{mine}/replies", CUSTOMER, {"body": "x"}))
            not_found(t, "another organization's ticket", post(t, f"/tickets/{mine}/replies", OTHER_AGENT, {"body": "x"}))
            invalid(t, "a blank body", post(t, f"/tickets/{mine}/replies", CUSTOMER_B, {"body": "  "}))
            t.status("signed out", post(t, f"/tickets/{mine}/replies", None, {"body": "x"}), 401, "unauthorized")


def spec(t):
    """Everything app/SPEC.md says."""
    for group in (ping, ticket_list, ticket_json, ticket_page, create_ticket, add_reply):
        group(t)
