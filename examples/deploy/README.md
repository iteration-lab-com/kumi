# Production deploy templates

Copy the file that matches how you host your compiled Kumi binary (`.kumi/release/<app>`):

- **[Dockerfile](Dockerfile)** — multi-stage Linux container build (Rust 1.101 builder matching the prebuilt cache -> minimal `debian:bookworm-slim` runtime, non-root user, `/data` volume, built-in `/_kumi/health` check).
- **[fly.toml](fly.toml)** — Fly.io deployment with persistent SQLite volume and automatic TLS.
- **[kumi.service](kumi.service)** — hardened `systemd` service unit for a Linux VPS (`LimitNOFILE=65536`, strict filesystem sandbox).
- **[Caddyfile](Caddyfile)** — zero-config HTTPS reverse proxy with unbuffered SSE streaming for `live = true` pages.

See [docs/deploy.md](../../docs/deploy.md) for all runtime environment variables, backups, PostgreSQL setup, and zero-downtime migration workflows.
