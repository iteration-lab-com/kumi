# Security policy

## Reporting a vulnerability

Report vulnerabilities privately through **GitHub Private Vulnerability Reporting**: on this repository's **Security** tab, choose **Advisories**, then **Report a vulnerability**. The direct link is

- <https://github.com/iteration-lab-com/kumi/security/advisories/new>

It opens a private advisory that only you and the maintainers can read, and the whole conversation stays there. There is no e-mail address for reports.

Do not open a public issue, discussion or pull request for a vulnerability. Please give us the time [below](#what-to-expect) to release a fix before publishing details. A useful report says:

- what you can do that you should not be able to (read or change data, run code, sign in as someone else, stop the server),
- the version or commit, the database (SQLite or PostgreSQL) and the operating system,
- the smallest thing that shows it: a request, a `spec.toml` and `body.rs`, a script for a pretend server. A failing test against one of the fuzz targets in `crates/*/tests/fuzz_*.rs` is the best form there is.

Do not test against a deployment that is not yours.

## What counts

[docs/security.md](docs/security.md) says who is trusted, what each boundary is and what enforces it. A vulnerability is a way across one of those boundaries:

- a script body that reads a file, the environment or the network, reaches the database connection or another script, runs a query its spec does not list, or passes `kumi check` while holding something the contract in [AGENTS.md](AGENTS.md) forbids;
- text in a `spec.toml`, a `view.html` or a title that ends up as code in what `kumi` generates;
- a request that the server reads differently from a proxy in front of it, that runs a script as a caller who did not sign in, or that crashes or hangs the server without the limits in [docs/deploy.md](docs/deploy.md) stopping it;
- a session cookie the server did not sign that names a caller, or a way into the dashboard without the role;
- a database server that signs the app in without knowing the password when the URL holds one;
- a build that says "unchanged" or "passed" for code that was not built or did not pass.

Not vulnerabilities, because the project says plainly that it does not defend against them ([docs/security.md](docs/security.md#what-is-not-defended)): no TLS in the server itself (a proxy does it), rate limits a script did not declare or that several processes each allow, what a signed-in user with a valid role can do within the scripts they may call, a script that uses a great deal of CPU or memory, and anything that needs write access to the machine, the build cache or the database. Reports that one of those matters more than the document admits are welcome all the same.

## Supported versions

Before 1.0 only the latest release is supported. A fix goes into the next release; there are no back-ports. From 1.0 on this section will name the supported lines.

## What to expect

| When | What |
|---|---|
| Within 7 days | An answer that we have the report. |
| Within 30 days | Whether we agree it is a vulnerability, how serious we think it is, and when a fix is planned. |
| When the fix is released | The advisory is published with the affected versions, and the changelog says what was fixed. |
| 90 days after the report | You are free to publish, fixed or not. If a fix needs longer we ask you, and say why. |

- **Credit.** The published advisory and the changelog name you as you ask to be named, with a link if you want one. If you would rather stay anonymous, say so and they do not.
- No legal action for research done in good faith against your own installation.

This is a small project. The times above are what we intend to keep, not a contract, and there is no bounty.
