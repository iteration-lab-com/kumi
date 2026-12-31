#!/usr/bin/env python3
"""Deterministic SQL seed for the support desk app (SPEC.md).

500 users (450 customers + 50 agents), 10,000 tickets, 30,000 replies, 0 notifications.
"""

TOPICS = [
    "Billing",
    "Card",
    "Domain",
    "Export",
    "Invoice",
    "Login",
    "Migration",
    "Permission",
    "Quota",
    "Refund",
    "Report",
    "Search",
    "Session",
    "Sync",
    "Token",
    "Upload",
    "Webhook",
    "Workspace",
]

BASE_MS = 1790000000000


def emit_chunks(table, cols, rows, chunk=500):
    col_sql = ", ".join(cols)
    for i in range(0, len(rows), chunk):
        vals = ",\n".join(rows[i : i + chunk])
        print(f"INSERT INTO {table} ({col_sql}) VALUES\n{vals};")


def main():
    print("BEGIN;")

    users = []
    for u in range(1, 501):
        role = "customer" if u <= 450 else "agent"
        label = f"Customer {u}" if role == "customer" else f"Agent {u - 450}"
        email = f"{role}{u}@example.com"
        users.append(f"({u}, '{label}', '{email}', '{role}')")
    emit_chunks("users", ["id", "name", "email", "role"], users)

    tickets = []
    replies = []
    reply_id = 1
    for t in range(1, 10001):
        cust = ((t - 1) % 450) + 1
        agent = 451 + ((t - 1) % 50)
        topic = TOPICS[(t - 1) % len(TOPICS)]
        subject = f"{topic} issue #{t} on account {cust}"
        subject_lower = subject.lower()
        body = f"Customer {cust} reported a {topic.lower()} issue on ticket {t}. Steps to reproduce were attached."
        status = "closed" if t % 5 == 0 else "open"
        created = BASE_MS + t * 1000
        updated = created + 3000
        tickets.append(
            f"({t}, {cust}, '{subject}', '{subject_lower}', '{body}', '{status}', 3, {created}, {updated})"
        )
        replies.append(
            f"({reply_id}, {t}, {cust}, 'Initial details for ticket {t}.', {created + 1000})"
        )
        reply_id += 1
        replies.append(
            f"({reply_id}, {t}, {agent}, 'Acknowledged ticket {t}, investigating now.', {created + 2000})"
        )
        reply_id += 1
        replies.append(
            f"({reply_id}, {t}, {cust}, 'Thanks, waiting on the update for ticket {t}.', {created + 3000})"
        )
        reply_id += 1

    emit_chunks(
        "tickets",
        ["id", "customer_id", "subject", "subject_lower", "body", "status", "reply_count", "created_ms", "updated_ms"],
        tickets,
    )
    emit_chunks("replies", ["id", "ticket_id", "author_id", "body", "created_ms"], replies)

    print("COMMIT;")


if __name__ == "__main__":
    main()
