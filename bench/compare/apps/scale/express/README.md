# The scale app in Express on Node

`gen.py` writes the Express implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

Express 5.3, Node 26, better-sqlite3, plain JavaScript (CommonJS), `node:test` with supertest, ESLint 10. The shared files (`src/db.js`, `src/auth.js`, `src/server.js`, `eslint.config.js`) are the invoice app's; `package-lock.json` is the invoice app's without EJS.

## Layout

```
src/
  server.js  app.js       the server; the app, which mounts one router per domain
  auth.js  db.js  validate.js
  routes/g00.js           a domain: one express.Router with its 25 endpoints
  routes/g01.js ...
support/setup.js          the app on a new in-memory database, for the tests
test/
  ping.test.js
  g00.test.js             the 75 tests of a domain
```

A router module per area mounted with `app.use("/g00", g00(db))` is the structure Express's routing guide gives for an app that outgrows one file. In a router each endpoint is written out: its two limits, its four prepared statements, its transaction and its handler, about 25 lines.

## What runs after an edit

- `./check.sh`: `eslint .`, the whole project. `./check-one.sh <domain> <endpoint>`: `eslint src/routes/<domain>.js`, the edited file. The rules in use look at one file at a time, so the narrow check finds what the whole one would.
- `./test.sh`: `node --test`, every test file in a process of its own, several at once.
- `./test-one.sh <domain> <endpoint>`: `node --test test/<domain>.test.js`, the edited endpoint's domain.

## Choices, and the alternatives

- **ESLint without `--cache`**: what `npm init @eslint/config` sets up. `eslint --cache` skips unchanged files and is the documented option for large projects.
- **No TypeScript.** Express projects are commonly plain JavaScript, as in the invoice app; the check is the linter, which finds syntax errors, undefined names and unused variables, not type errors.
- **A test file per domain**, mirroring the routers. Node starts a process per test file, so a file per endpoint would mean 300 processes for the whole suite; per domain is what keeps the whole suite fast.
- **Test concurrency** is Node's default: one fewer than the processors it may use.
- **The test helper is outside `test/`**, because Node's runner treats every file in that folder as a test file.
