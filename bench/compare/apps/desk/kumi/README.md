# Support desk — Kumi

The support desk app of [SPEC.md](../SPEC.md) written with Kumi: one process and one binary serving role-scoped HTML/JSON pages, indexed prefix search, live SSE ticket updates (`watch`), and transactional replies with atomic background notification jobs.

The default SQLite adapter uses WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`, `temp_store=MEMORY`, `cache_size=-500` (`-2000` on the one write connection) and the query planner stability guarantee. Server readers request `mmap_size=33554432` only when the database exceeds 8000 KiB on connection setup.
