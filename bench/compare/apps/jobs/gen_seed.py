#!/usr/bin/env python3
"""The data every implementation of the jobs app (bench/compare/apps/jobs) starts from. Deterministic: same file every run.

usage: gen_seed.py > seed.sql     (plain INSERTs; valid for SQLite and Postgres)

1,000 accounts, each with 20 orders (20,000 orders), no reports, no sweeps.
Order n belongs to account ((n - 1) // 20) + 1 and is for 500 + (n % 191) * 25 cents.
Every seeded account has had its welcome mail (welcomed = 1) and is not dormant.
Accounts 1 to 100 were last seen at T0 - 90 days, the others at T0 + id seconds: with the cut-off of
SPEC.md (T0 - 30 days) the first sweep marks exactly accounts 1 to 100 and every later sweep marks none.
"""
ACCOUNTS, ORDERS_PER_ACCOUNT, LONG_GONE = 1000, 20, 100
T0 = 1_790_000_000_000
DAY = 86_400_000


def rows(table, cols, values, chunk=500):
    for i in range(0, len(values), chunk):
        print(f"INSERT INTO {table} ({cols}) VALUES")
        print(",\n".join(values[i : i + chunk]) + ";")


accounts, orders = [], []
n = 0
for a in range(1, ACCOUNTS + 1):
    seen = T0 - 90 * DAY if a <= LONG_GONE else T0 + a * 1000
    accounts.append(f"({a}, 'account{a}@example.com', 'Account {a}', {T0 - 100 * DAY + a * 1000}, {seen}, 1, 0)")
    for _ in range(ORDERS_PER_ACCOUNT):
        n += 1
        orders.append(f"({n}, {a}, {500 + (n % 191) * 25})")

print("BEGIN;")
rows("accounts", "id, email, name, created_ms, last_seen_ms, welcomed, dormant", accounts)
rows("orders", "id, account_id, amount", orders)
print("COMMIT;")
