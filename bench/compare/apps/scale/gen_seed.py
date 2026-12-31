#!/usr/bin/env python3
"""Print the rows every implementation of the scale app starts with: the same on every run.

Each of the ten tables gets 100 rows; row `id` belongs to user 1 + (id - 1) % 10 and starts at
amount 100 * id. The ledger starts empty.
"""
TABLES = ["invoices", "contracts", "customers", "products", "orders", "payments", "refunds", "subscriptions", "plans", "credits"]
ROWS = 100

print("BEGIN;")
for table in TABLES:
    rows = ", ".join(f"({i}, {1 + (i - 1) % 10}, {100 * i}, '{table} {i}')" for i in range(1, ROWS + 1))
    print(f"INSERT INTO {table} (id, owner_id, amount, note) VALUES {rows};")
print("COMMIT;")
