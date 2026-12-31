#!/usr/bin/env python3
"""The data every implementation of the live board (bench/compare/apps/board) starts from. Deterministic: same file every run.

usage: gen_seed.py > seed.sql     (plain INSERTs; valid for SQLite and Postgres)

10,000 users, 100 boards, 6,000 tasks: 60 per board, 20 in each of the three columns.
Every watcher of the load client is another user, so there are as many users as the largest audience.
Task n is on board ((n - 1) // 60) + 1; so board b has tasks (b - 1) * 60 + 1 .. b * 60.
Within a board the k-th task (k = 0..59) is in column STATUSES[k % 3] and assigned to user ((n - 1) % 100) + 1: the first 100 users have tasks.
Every board starts at version 0.
"""
USERS, ASSIGNEES, BOARDS, TASKS_PER_BOARD = 10_000, 100, 100, 60
STATUSES = ("todo", "doing", "done")


def rows(table, cols, values, chunk=500):
    for i in range(0, len(values), chunk):
        print(f"INSERT INTO {table} ({cols}) VALUES")
        print(",\n".join(values[i : i + chunk]) + ";")


users = [f"({u}, 'user{u}@example.com', 'User {u}')" for u in range(1, USERS + 1)]
boards = [f"({b}, 'Board {b}', 0)" for b in range(1, BOARDS + 1)]
tasks = []
n = 0
for b in range(1, BOARDS + 1):
    for k in range(TASKS_PER_BOARD):
        n += 1
        tasks.append(f"({n}, {b}, {(n - 1) % ASSIGNEES + 1}, '{STATUSES[k % 3]}', 'Task {k + 1} of board {b}')")

print("BEGIN;")
rows("users", "id, email, name", users)
rows("boards", "id, name, version", boards)
rows("tasks", "id, board_id, assignee_id, status, title", tasks)
print("COMMIT;")
