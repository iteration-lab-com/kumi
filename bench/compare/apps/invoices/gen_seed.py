#!/usr/bin/env python3
"""The data every implementation of the invoice app (bench/compare/apps/invoices) starts from. Deterministic: same file every run.

usage: gen_seed.py > seed.sql     (plain INSERTs; valid for SQLite and Postgres)

100 users, 1,000 customers (10 per user), 10,000 invoices (10 per customer), 30,000 lines (3 per invoice).
Invoice n belongs to customer ((n - 1) // 10) + 1, whose owner is user ((customer - 1) // 10) + 1.
So user 1 owns customers 1..10 and invoices 1..100.
"""
USERS, CUSTOMERS_PER_USER, INVOICES_PER_CUSTOMER, LINES_PER_INVOICE = 100, 10, 10, 3
T0 = 1_790_000_000_000


def rows(table, cols, values, chunk=500):
    for i in range(0, len(values), chunk):
        print(f"INSERT INTO {table} ({cols}) VALUES")
        print(",\n".join(values[i : i + chunk]) + ";")


users = [f"({u}, 'user{u}@example.com', 'User {u}')" for u in range(1, USERS + 1)]
customers, invoices, lines = [], [], []
c = n = l = 0
for u in range(1, USERS + 1):
    for _ in range(CUSTOMERS_PER_USER):
        c += 1
        customers.append(f"({c}, {u}, 'Customer {c}', 'billing{c}@example.com')")
        for _ in range(INVOICES_PER_CUSTOMER):
            n += 1
            total = 0
            for k in range(LINES_PER_INVOICE):
                l += 1
                quantity, unit_price = 1 + (l % 5), 1000 + (l % 97) * 100
                total += quantity * unit_price
                lines.append(f"({l}, {n}, 'Item {k + 1} of invoice {n}', {quantity}, {unit_price})")
            status = ("draft", "sent", "paid")[n % 3]
            invoices.append(f"({n}, {u}, {c}, '{status}', {total}, {T0 + n * 1000})")

print("BEGIN;")
rows("users", "id, email, name", users)
rows("customers", "id, owner_id, name, email", customers)
rows("invoices", "id, owner_id, customer_id, status, total, created_ms", invoices)
rows("lines", "id, invoice_id, description, quantity, unit_price", lines)
print("COMMIT;")
