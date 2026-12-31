#!/usr/bin/env python3
"""The data every implementation of the helpdesk app starts from. Deterministic: the same file every run.

usage: gen_seed.py > seed.sql     (plain INSERTs)

Organizations 1 to 5 have 20 users and 400 tickets each. Organization o has the users (o-1)*20+1 to o*20:
the first is its admin, the next four are its agents, the other fifteen its customers. It has the tickets
(o-1)*400+1 to o*400, and ticket n has the replies 2n-1 (from its customer) and 2n (from an agent; an
internal note when n is even). Organization 6 is new: one admin (user 101) and nothing else.
"""
ORGS, USERS, AGENTS, TICKETS = 5, 20, 4, 400
CUSTOMERS = USERS - 1 - AGENTS
T0 = 1_790_000_000_000
MINUTE = 60_000

ORG_NAMES = ["Northwind", "Contoso", "Fabrikam", "Tailspin", "Wingtip", "Newcomer"]
FIRST = ["Ada", "Grace", "Alan", "Edsger", "Barbara", "Donald", "Margaret", "Ken", "Frances", "Dennis", "Radia", "Tony", "Hedy", "John", "Karen", "Niklaus", "Lynn", "Robin", "Shafi", "Leslie"]
LAST = ["North", "West", "East", "South", "Lake"]
TOPICS = [
    ("Cannot sign in", "The sign-in page says my password is wrong, and the reset mail never arrives."),
    ("Invoice shows the wrong amount", "Last month's invoice has the old price on it."),
    ("Export stops halfway", "The export of our orders ends after a few hundred rows."),
    ("Printer label is cut off", "The right edge of every shipping label is missing."),
    ("How do I add a colleague?", "I would like a second person on our account."),
    ("App is slow in the morning", "Between eight and nine every page takes ten seconds."),
    ("Delivery address cannot be changed", "The save button on the address form does nothing."),
]
STATUSES = ["open", "open", "pending", "closed", "open"]
PRIORITIES = ["low", "normal", "high", "urgent"]
TAGS = ["account", "billing", "bug", "export", "how-to", "printing", "shipping", "slow"]
CANNED = [
    ("Ask for a screenshot", "Hi {{customer_name}}, could you send us a screenshot of what you see?"),
    ("Closing for now", "We have not heard from you, so we are closing ticket {{ticket_id}}. Answer to open it again."),
    ("Password reset", "Hi {{customer_name}}, we have sent you a new reset link. Kind regards, {{agent_name}}"),
    ("Thank you", "Thank you for telling us!"),
    ("We are on it", "Hi {{customer_name}}, {{agent_name}} is looking into ticket {{ticket_id}}."),
]
SLA = [("urgent", 4), ("high", 24), ("normal", 72)]  # none for "low"


def quoted(text):
    return "'" + text.replace("'", "''") + "'"


def rows(table, cols, values, chunk=500):
    for i in range(0, len(values), chunk):
        print(f"INSERT INTO {table} ({cols}) VALUES")
        print(",\n".join("(" + ", ".join(quoted(v) if isinstance(v, str) else "NULL" if v is None else str(v) for v in row) + ")" for row in values[i : i + chunk]) + ";")


organizations = [(o + 1, name) for o, name in enumerate(ORG_NAMES)]
users, tickets, replies, tags, ticket_tags, canned, sla = [], [], [], [], [], [], []
for o in range(ORGS):
    first_user = o * USERS + 1
    for u in range(USERS):
        role = "admin" if u == 0 else "agent" if u <= AGENTS else "customer"
        users.append((first_user + u, o + 1, f"user{first_user + u}@example.com", f"{FIRST[u]} {LAST[o]}", role))
    tags += [(o * len(TAGS) + i + 1, o + 1, name) for i, name in enumerate(TAGS)]
    canned += [(o * len(CANNED) + i + 1, o + 1, title, body) for i, (title, body) in enumerate(CANNED)]
    sla += [(o * len(SLA) + i + 1, o + 1, priority, hours) for i, (priority, hours) in enumerate(SLA)]
    for k in range(TICKETS):
        n = o * TICKETS + k + 1
        customer = first_user + 1 + AGENTS + (k + k // CUSTOMERS) % CUSTOMERS
        agent = first_user + 1 + (k // 3) % AGENTS
        subject, body = TOPICS[k % len(TOPICS)]
        created = T0 + n * 10 * MINUTE
        tickets.append((n, o + 1, customer, None if k % 3 == 0 else agent, subject, body, STATUSES[k % len(STATUSES)], PRIORITIES[(k // 5) % len(PRIORITIES)], created, created + 5 * MINUTE))
        internal = n % 2 == 0
        replies.append((2 * n - 1, n, customer, f"One more thing about ticket {n}: it started this week.", 0, created + 2 * MINUTE))
        replies.append((2 * n, n, agent, f"Note on ticket {n}: seen this before, check the log." if internal else f"Thanks, we are looking into ticket {n}.", int(internal), created + 5 * MINUTE))
        if k % 2 == 0:  # two tags on every second ticket
            a = o * len(TAGS) + 1 + (k // 2) % len(TAGS)
            b = o * len(TAGS) + 1 + (k // 2 + 3) % len(TAGS)
            ticket_tags += [(n, a), (n, b)]
users.append((ORGS * USERS + 1, ORGS + 1, f"user{ORGS * USERS + 1}@example.com", "Vera Newcomer", "admin"))

print("BEGIN;")
rows("organizations", "id, name", organizations)
rows("users", "id, org_id, email, name, role", users)
rows("tickets", "id, org_id, customer_id, assignee_id, subject, body, status, priority, created_at, updated_at", tickets)
rows("replies", "id, ticket_id, author_id, body, internal, created_at", replies)
rows("tags", "id, org_id, name", tags)
rows("ticket_tags", "ticket_id, tag_id", ticket_tags)
rows("canned_responses", "id, org_id, title, body", canned)
rows("sla_policies", "id, org_id, priority, resolve_hours", sla)
print("COMMIT;")
