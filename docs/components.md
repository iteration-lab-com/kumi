# Components: ready-made modules, copied in

```
kumi components                  # the components this kumi carries, with a line each
kumi add api-keys --dry-run      # what it would add and what it can reach; writes nothing
kumi add api-keys                # copy it into the app in this folder
kumi add tags --from ../shared   # a component from a folder of your own
kumi init shop --with accounts,teams   # a new app that starts with components
kumi add tags --from https://example.com/acme/components.git#v2   # from a git repository, at a tag
kumi component status            # what the app changed in each since it was copied; whether a newer version is there
kumi component update api-keys   # bring a newer version in, by a three-way merge
kumi component remove api-keys   # remove its own files, reference copy and lock entry
```

A component is a module many apps need (API keys, an audit log, billing through a payment provider) written as an ordinary part of a Kumi app: scripts, the tables they use, views. `kumi add` copies it into your app. From then on the files are yours: there is no package to depend on, nothing is fetched when the app is built or started, and you change the copy as you would any script. The examples came along with the code, so `kumi test` holds the component to its contract in your app, also after you changed it.

## The components kumi carries

| Name | What it gives an app |
|---|---|
| `api-keys` | Keys a signed-in user creates, lists and revokes at `/api-keys`. A key is shown once and stored as its SHA-256; `api_keys/whoami` is the pattern by which any script accepts a key as the caller. |
| `audit-log` | A table of who did what to what, the query a script adds to record into it (in the script's own transaction), and an admin page at `/audit` with paging and a filter by subject. |
| `teams` | Teams a user creates and owns, invitations by mail (a link good for seven days and one use, stored as its hash), roles per member (`owner`, `admin`, `member`) read on every call, and the query by which a script of the app asks whether the caller is in a team. |
| `accounts` | Accounts with a password for an app that has none: sign-up, sign-in, sign-out here and everywhere, a changed password, a reset by a mailed one-time link, the address confirmed by a mailed link, rate limits on sign-in and reset. Brings the `users` table (an app that has one is refused by name) and, for development, two accounts in the seed file: `ada@dev.example` (an admin) and `grace@dev.example`, password `kumi-demo`. |
| `notifications` | A list per user of what they were told, with an unread count, on a live page that updates by itself; the query by which any script notifies someone; mail for the kinds a user chose, to an address its mailbox confirmed with a code. |
| `admin` | An admin screen for a table you name (`--set table=customers --set search=name`): a list with paging and a search, a row with the form that changes it, delete with a confirmation, for `role:admin`. Made column by column from the table's definition. |
| `feature-flags` | Flags for everyone, single users and single teams; a script asks with `cx.flags`, which the server answers from memory; an admin page at `/admin/flags` sets them, in effect at once. |
| `comments` | Comments on any row of the app (a kind and an id): add, remove one's own, a partial to include on a page of yours, a thread page; live through `watch`. Closed until the app says, per kind, who may see the thing commented on. |
| `webhooks-out` | The app's own outgoing webhooks: endpoints a user registers, events queued by one query and delivered by a job, signed with HMAC-SHA-256 over time and body (what the incoming `hmac-sha256` check verifies), retried with growing pauses, a delivery log per endpoint. |
| `stripe-billing` | Subscriptions through Stripe: `POST /billing/checkout`, the billing portal, the webhook at `/stripe/webhook` (its signature checked by the server, [capabilities.md](capabilities.md#signed-webhooks)) that keeps a customer per user and each subscription's state, and a billing page. Reaches `api.stripe.com` with `STRIPE_KEY`. |
| `oauth-signin` | Sign in with an outside account (Google, GitHub, any OpenID Connect provider): the authorization-code flow with PKCE and a state that only the browser that began can finish; tied to a user by an address both sides confirmed. Expects `users` with `verified_ms`. |
| `two-factor` | A second step at sign-in: codes from an authenticator app (TOTP), enrolment with a secret shown once, eight recovery codes stored hashed, and the step itself with five tries per sign-in. Turned on by a few lines in each sign-in script (its README has them). |
| `magic-link` | Sign in by a mailed one-time link: good once, for fifteen minutes; opening the link signs nobody in (a button does); one answer for every address; limits per caller and per mailbox. Expects `users` with `email` and `role`. |
| `search` | Full-text search over a table you name (`--set table= field= owner=`): a page that finds the caller's own rows by words and beginnings of words, a partial for a hit. SQLite FTS5 kept in step by a job (or at once, by one line in your writing scripts); on PostgreSQL a GIN index the database keeps. No scan exception. |
| `tags` | Tags a user puts on any row of the app (a kind and an id): add, remove, a partial for a tag with its remove button, the queries for a row's tags and for a list filtered by a tag, a page of one's tags. A user's tags are their own. |
| `activity-feed` | An activity feed per user and per team: the query any script records with, a live page of one's own feed, fifty to a page, and a team's feed that is closed until the app says who is in a team (with `teams`, one query). |
| `csv-export` | A CSV download of a table you name (`--set table= owner=`): the caller's own rows, every column, as one file a link points at (`GET /export/<table>.csv`, a script that answers a file), quoted as RFC 4180 has it, and no cell a spreadsheet would run as a formula. Up to 50,000 rows in one answer; its README says how a job and a kept file take over beyond that. |
| `attachments` | Files attached to any row of the app (a kind and an id): upload (PDF, pictures, plain text, by what the bytes are), a live list with a signed link to each, remove one's own, a partial for one file. Closed until the app says, per kind, who may see the thing. |
| `avatars` | A picture per user: upload and replace it (PNG, JPEG, GIF, WebP by what the bytes are; no SVG), remove it, a page for one's own, and a partial that shows anyone's on a page of yours. A table of its own by the user's id, so it fits `accounts` and any users table. |
| `clerk-auth` | Clerk authentication and organization sync: `POST /auth/clerk/exchange` verifies a Clerk RS256 session JWT against env-configured JWKS (`CLERK_ISSUER`, `CLERK_JWKS_JSON`, optional `CLERK_AUDIENCE`/`CLERK_AZP`) with `verify_rs256_jwt_with_leeway`, upserts user and organization membership, and signs into a Kumi session; `POST /webhooks/clerk` verifies Svix signatures (`scheme = "svix"`) and idempotently syncs users (including `user.deleted` + `cx.session.end_all`) and organization memberships. |

Each has files for SQLite and PostgreSQL, and is tested with every release of `kumi`: added to the example app, whose whole test suite then runs, and used over HTTP. `kumi components` prints the list the installed command has.

**Scripts share no code, also with a component.** What another framework would give you as a function to call (`audit(...)`, `require_api_key(...)`) is here a query and a few lines that the calling script holds itself; each component's README gives them to paste, and one of its own scripts is that pattern, working and tested.

## A new app that starts with components

`kumi init <name> --with accounts,teams` makes a new app and adds the named components to it, each exactly as `kumi add` does (shown, checked and tested with the app, then written), `accounts` first because others expect its users table. Besides the empty app's files it writes what components need of an app: `layouts/main.html`, `seed.sql`, and a home page (`scripts/home/index`, `GET /`). What it leaves passes `kumi test` and serves. A component that is made for a table of the app (`admin`, `search`, `csv-export`) cannot be named there: a new app has no table to tell it; add it once the table exists. If one component cannot be added, the app keeps the ones before it and the command says which.

`examples/starter` is such an app, committed as it is made (`kumi init starter --with accounts,teams,api-keys,audit-log,notifications,feature-flags`): a test makes it again and compares, and another serves it and walks through it over HTTP, from a sign-up to an admin's flag. Its README is written for a person.

## What `kumi add` does

1. **Finds the component**: one of those the `kumi` command carries inside it (`kumi components`), a folder (`--from <folder>`: the component's own folder, or a folder that holds one folder per component, also under `components/`), or a git repository (`--from <address>`, [below](#a-component-from-a-git-repository)).
2. **Says what it would add and what it can reach, before it writes anything**: the scripts with their routes and who may call them, the tables and indexes for `schema.sql`, the migration, and its reach: the tables of your app it reads and writes, every other server it sends requests to and the secret each is sent, whether it sends mail, signs callers in or hashes passwords, the jobs it brings, and the jobs of your app its scripts may queue (a script that names one in `jobs = [..]` can start it when it likes, with the input it likes). The reach is not what the component's author says about it: it is read from the `[effects]` of the component's own scripts, which is what `kumi check` and the running server hold a script to. Its SQL files are held to nothing, so they are read too: a table of your app that a trigger, a view or an index in its `schema.sql` names, or a row of its `seed.sql`, counts as read or written and is listed with the statement that names it (`its schema.sql names tables it does not bring: the trigger tags_audit names users`); a foreign key to a table of yours does not count. A statement that names one of kumi's own tables (`kumi_...`: the queue, the mail, who is signed out) is refused. What a component says about itself (its summary, its next steps, the routes and hosts in its specs) is printed on this screen, so text with a control character in it is refused: it could move the cursor and write over the lines above. And a component's folder is files and folders only: a link in it is refused, wherever it points.
3. **Refuses instead of overwriting.** A script folder, a table, an index, a partial, a static file, a route or a job name that the app already has stops the add with `E053`, and both sides are named. So does a table or a column the component expects of the app and the app lacks (`E054`).
4. **Proves the app with the component in it, in a copy.** Your app's files (with the files its examples send, such as `fixtures/a.png`) are copied to `.kumi/add/app`, the component is added there, and `kumi check` and `kumi test` run on the copy: the whole app, so a component that breaks one of your scripts is found too. If anything fails (`E055`, with the check's diagnostic or the failed test), your app has not been touched.
5. **Writes**, only then: the scripts, partials and static files; the component's statements at the end of your schema file, and its development rows at the end of your seed file (statement by statement, as `kumi land` merges them); `migrations/NNNN_add_<name>.sql` with the number after your last, when the app has migrations; the component's folder as it was, under `components/<name>/`; and `components.lock`.
6. **Prints what is left for you**: each secret to set, with what belongs in it, then what the component's author listed (a link to put in a layout), then where its README is.

Nothing is committed. Read the diff, then commit it like any change. Two branches that each add a component land one after the other with `kumi land`: the lock is combined component by component, both reference copies stay, and the second branch's migration takes the next number ([landing.md](landing.md)).

`--dry-run` stops after step 3 and exits 0 when the component could be added. `--json` prints one object instead of the lines: `component`, `version`, `scripts`, `files`, `schema_adds`, `migration`, `reach` (`defines`, `reads`, `writes`, `hosts` with their `secret`, `webhooks`, `statements` (each table a SQL file names, with `in`, `by` and `table`), `secrets`, `mail`, `session`, `password`, `jobs`, `queues` (the app's jobs it may queue, each with the `scripts` that may), `routes`), `verify`, `problems` (each with `code`, `file`, `message`, `fix`), `added` and `next`.

## What is in the app afterwards

| Path | What | Whose |
|---|---|---|
| `scripts/<shard>/…`, `partials/…`, `static/…` | the component's scripts and files | yours: change them freely |
| the end of `schema.sql` and of the seed file | its tables, indexes and development rows | yours |
| `migrations/NNNN_add_<name>.sql` | how an existing database gets the tables | yours; like any migration, not to be changed once a real database has run it |
| `components/<name>/` | the component as it was when you added it: manifest, README, every file | a reference copy. Leave it as it is: it is what a later version is compared with |
| `components.lock` | which components were added, at which version, and the SHA-256 of every file as it was copied | written by `kumi`; commit it, do not edit it |

`components/<name>/README.md` is written for whoever works on the app next: what the component does, what to do after adding it, what is safe to change.

## Updates

The copy is yours, and it does not have to stand still. A component has a version, a whole number that only grows, and a newer `kumi` (or the folder you added from) may carry a newer one.

```
$ kumi component status
api-keys 1 (first-party) · version 2 is available: `kumi component update api-keys`
  files: 9 as copied · 1 changed in the app (scripts/api_keys/list/view.html) · 0 removed
  schema: 2 statements as copied · 0 changed or removed in the app
  reference copy (components/api-keys/): as it was added
```

`status` compares each copied file with the hash in `components.lock`, each of the component's schema statements with the app's schema file, and the version in the lock with the one this `kumi` carries (`--from <folder>` for a component that came from a folder; a component from a git repository is compared with the address the lock recorded). It changes nothing. `--json` prints the same as a list.

An update is new code: before it writes anything it prints **what the new version can reach**, as `kumi add` does, and marks with `new:` every line the version in the app did not have: another server (which may be sent a secret the app set long ago), a route anyone may call, a table of the app it now writes, a table its migration step names (`--json`: `reach`, and `reach_new` with the marked lines). Read those lines. `kumi component update <name>` merges three things: **what was copied** (the reference copy in `components/<name>/`), **the newer version**, and **the app's files as they are now**.

| A file that… | …is |
|---|---|
| upstream did not change | left as the app has it, whatever the app did with it |
| the app did not change, and upstream changed, added or removed | upstream's (written, added, removed) |
| both changed to the same bytes | left |
| **both changed, differently** | **refused (`E056`). Never merged by guess.** |

- **A refusal keeps both versions.** The three texts are written side by side under `.kumi/component-update/<name>/`: `<path>.base` (as it was copied), `<path>.yours` (the app's now), `<path>.upstream` (the newer version). `diff <path>.base <path>.upstream` is what upstream changed. Bring that change into the app's file by hand, run `kumi test`, and update again with `--keep <path>`: "my version of this file already holds what upstream changed". The app's file then stays, and the update goes on.
- **`schema.sql` and the seed file are merged statement by statement**, as `kumi land` merges them: the app's file, without the statements upstream removed, with a definition upstream changed in the place of the old one, with upstream's new statements at the end. A statement that the app changed and upstream changed too is `E056`, with the statement as it was copied, the app's and upstream's; write the one definition both need (and its migration), then `--keep schema.sql`.
- **A changed schema becomes the app's next migration** when the app has migrations: the component's own step for the versions passed, where it ships one (`migrations/<version>.sql`: for a change that must carry rows over), otherwise what `kumi migrate new` writes from the difference. It takes the number after the app's last.
- **All of it happens in a copy first** (`.kumi/update/app`), which is checked and tested like an `add`. An update is all or nothing: one refused file refuses the update, and a newer version that fails a test in your app (`E055`) changes nothing.
- Afterwards `components/<name>/` holds the new version and the lock its hashes, so the files you kept your own changes in show as changed against the version you are now on.

`--dry-run` says what would change and writes nothing, not even the side-by-side files. `--json` prints one object: `component`, `from_version`, `to_version`, `files_updated`, `files_removed`, `files_kept`, `schema_changes`, `migration`, `verify`, `problems`, `updated`.

**Why the reference copy is in your repository.** A three-way merge needs the version your files were copied from. The `kumi` that carries version 3 no longer carries version 1; a folder under `.kumi/` is ignored by git and emptied by `kumi clean`, so a fresh clone or a teammate's agent would have no base; asking git for "the file as of the commit that added it" needs a history nobody rebased. A committed folder of a few kilobytes works for every component, wherever it came from, and gives two more things: the README where the next agent looks for it, and `diff -r components/<name>/scripts scripts` as the plain answer to "what did we change". The lock's hashes guard it: when it no longer matches them, someone edited it by mistake, `status` says which file, and `update` refuses (`E057`) rather than merge from a base that is not the base.

## What a component is

A folder named after the component:

```
api-keys/
  component.toml
  README.md
  scripts/<shard>/<name>/spec.toml, body.rs, view.html
  schema.sql                   statements for the app's schema file
  seed.sql                     rows for development (optional)
  migrations/<version>.sql     optional: the step from the version before, when `kumi migrate new`
                               cannot write it (rows to carry over)
  partials/<name>.html         (optional)
  static/<file>                (optional)
  postgres/…                   the same paths again, where an app on PostgreSQL needs another file
```

```toml
# component.toml
name = "stripe-billing"
version = 2                    # a whole number that only grows
summary = "A Stripe customer per user, checkout, the webhook, a billing page."
format = 1                     # the format of app files it is written in: kumi.toml's `format`
databases = ["sqlite"]         # "postgres" too when it has the files under postgres/
layout = "main"                # the layout its pages name
next = ["Link to /billing from your layout."]

[settings]                     # every secret its scripts name, and what to put there
STRIPE_KEY = "A Stripe secret key (sk_...). Sent to api.stripe.com with every request."

links = [{ href = "/billing", label = "Billing" }]   # pages people get to by a link; role = "admin", form = true, for = "signed-out"

[expects.users]                # a table of the app it needs, with columns: "int", "text", "bool" or "any"
id = "int"

[[kumi_toml]]                # lines the app's kumi.toml needs, told while it has no such key
key = "login"
lines = 'login = "/login"'
why = "so that a signed-out browser is sent to the sign-in page"
```

- **What is left to do is said one way, and only while it is to do.** After adding, `kumi add` lists the steps left to the adopter. Three kinds are not free text: the pages to link to (`links`: told while no layout, partial or view of the app holds that address), the lines `kumi.toml` needs (`[[kumi_toml]]`: told while it has no such key), and `SITE`, the app's address, in every body that still holds the address of a development server. So two components never ask for the same thing in two wordings, and a step that is done is not asked for again. `next` holds what only the component can say. `kumi init --with` does the first two itself: its layout links to every component's page (the pages of a role on the home page, for that role), and the lines go into `kumi.toml` once the component is in. A link says whom it is for: every link is for someone signed in unless it says `for = "signed-out"` (a sign-in page) or `role = "admin"`; the layout `kumi init --with` writes shows each to those it is for, so a signed-in caller is never shown the way in.
- **Nothing but these files.** A component cannot bring a layout, a `kumi.toml`, a migration with one of the app's numbers, a symbolic link, or any other file: `E050`.
- **`schema.sql` defines, `seed.sql` adds rows to the component's own tables.** `CREATE TABLE`, `CREATE INDEX`, `CREATE VIEW` and `CREATE TRIGGER` in the first, `INSERT INTO <a table it brings>` in the second, and nothing else in either (`E050`): a component's statements do not drop, alter or fill a table of the app.
- **A new version raises `version`** and changes the files. Nothing else says what changed: `update` compares the files.
- **`[settings]` describes every secret the scripts name, and no other** (`E050` otherwise): what you are told to set is exactly what the scripts can send.
- **SQL is never translated.** A component says which databases it has files for; one without files for yours is refused (`E052`).
- **The caller is `cx.actor.id`.** A component's own tables hold a `user_id` with no foreign key to a table of the app, so it fits whatever your users table is called. Add the foreign key if you want one: the table is yours.
- **The layout.** A page names its layout and layouts are the app's. When the app has no layout of the name the component's pages use, `kumi add` says which ones it has, and `--layout <name>` replaces that one line in each page's spec as it is copied.
- **Parameters, for the few components that are made for something of yours.** Most components are copied as they are: what you want different, you change in the copy. A component like `admin` cannot be: it is a screen for *a table of your app*. Such a component declares what it must be told (below), and nothing else is ever substituted.

## A component that is told something: `--set` and `--as`

```
kumi add admin --set table=customers --set search=name
kumi add admin --as admin-users --set table=users --set search=email
```

```toml
# component.toml
[parameters.table]
kind = "table"            # a table of the app's schema; "column": a text column of it; "word": a lower-case word; "text": a line of plain text
about = "the table to make the screen for; it needs an integer primary key called id"
```

- **A value is held to its kind before anything is written.** A `table`, a `column` and a `word` are lower-case words (letters, digits, single underscores; at most 63 characters), and only those may stand in a file's name. A `text` is one line of at most 200 letters, digits, spaces and `- . , : ! ? ( ) + @ #`: it goes into the contents of files, so it may hold nothing that closes a string, a tag or a statement, and a file's name may not hold it (`E050` for such a component). Anything else is `E058`, every path is checked again after the values are filled in, and an update holds the values the lock recorded to the same rule: what you pass, or what an agent was told to pass, cannot lead a file out of the app.
- **`__name__` in the component's files and paths is replaced by the value** (`scripts/admin___table__/list` becomes `scripts/admin_customers/list`). A parameter that is missing, or names a table or column the app's schema does not have, is `E058` with what each parameter is for.
- **A table brings its columns.** A line that holds `__column__` is written once per column of the table (not for `id`); one that holds `__column:int__`, `__column:text__`, `__column:int?__` or `__column:text?__` (`int*`, `text*` for both) once per column that can be changed as that type. Lines that follow each other are written column by column, so they stay in the table's order. A column with a rule of its own (a key to another table, `UNIQUE`, `CHECK`) is shown and not changed; other types are left out. Lines between `__each_ref__` and `__end__` are written once per column of another table that points at this one (`__ref_table__`, `__ref_column__`).
- **What it was made with is said before it is written, and recorded.** `kumi add` prints the values, which columns it edits and which it only shows, and the tables it reaches, which now include yours. `components.lock` holds the values and the columns as they were (`[admin.set]`, `columns`, `refs`), so what was copied can be made again exactly: `status` and `update` fill the template with the lock's record, not with the schema as it has become. A column added to the table later is yours to add to the scripts.
- **`--as <name>`** gives the copy a name of its own in this app (its entry in the lock, its folder under `components/`), so one component can be added for several tables. The lock records which component it is.
- **The result must still pass.** The scripts made for your table are checked and tested like any component, their property tests included: a table your app holds to an invariant that a generic form would break is refused (`E055`, with the invariant), and nothing is written.

## A component from a git repository

```
kumi add tags --from https://example.com/acme/components.git --dry-run
kumi add tags --from https://example.com/acme/components.git#v2
kumi add tags --from git@example.com:acme/components.git#main
```

`--from` takes an address where it takes a folder: `https://…`, `ssh://…`, `git@host:path` or `file://…`, followed by `#<branch, tag or commit>` when it is not the default branch. The repository holds the component at its root, under `<name>/` or under `components/<name>/`.

- **One commit is fetched** (`git fetch --depth 1`, with the `git` on your machine and the access it has) into a new folder in the temp folder, read, and removed again. Nothing of the repository runs: no hooks, no other transport, and a symbolic link in a component is refused (`E050`), from a repository or a folder.
- **The lock records where it came from and which commit it was**: `source = "git"`, `url` (without a user name or password, if the address had them), `ref` when you named one, and `commit`. The commit is what you reviewed; `components/<name>/` holds its files as they were.
- **`kumi component status` and `update` go back to that address**, at the ref you named (a tag that has not moved has nothing newer; a branch may). `--from` names another address, ref or folder. An update is the same three-way merge, verified in a copy, and it shows the newer version's reach again before it writes.
- **A private repository** needs no setting of kumi's: whatever lets `git fetch <address>` work in your shell (an ssh key, a credential helper) is used. `kumi` never asks for a password: without access the fetch fails, and says so.

## Reading a component before adding it

Two more things the screen says and one it cannot. A route of the component that is not a route of yours and still fits some of your addresses (`GET /invoices/export` beside your `GET /invoices/:id`, or `POST /:anything`) is a `note:`: where both fit, the one with the part written out answers. Files a component carries for the other database are held to the same shapes as the ones it copies. And a component's pages and its `static/*.js` run in your app's origin in every visitor's browser: the reach is about the server, and what a component's page does in the browser as the signed-in user is its code, to be read.

A first-party component is tested with every release of `kumi` (each is added to the example app, whose whole test suite then runs). A component from anywhere else is code like any other code you take into your app, and nobody tested it for you: read it. The screen `kumi add <name> --from <folder or address> --dry-run` prints is made for that. For a component that is not first-party it adds, to what every add prints:

```
kumi add: `tags` 2 (from https://example.com/acme/components.git) into `invoicing`: Tags a user keeps.
  commit 5f0c…e1 (v2)
  This is code from elsewhere. kumi's own tests never ran it, and its summary above is its author's.
  …
  script by script:
    tags/add     POST /tags (user)
                   writes tags
    tags/digest  job, every 1d
                   reads tags, users (yours) · sends mail
  read first (1):
    - tags/digest reads your table users and sends mail
```

- **Script by script**: how each is called and by whom, the tables it reads and writes (yours are marked), the servers it sends requests to and the secret each is sent, and whether it sends mail, signs callers in or handles passwords.
- **Read first**: the widest things the component declares, each with the file to open: a script that can sign a caller in, one that is open to anyone and reads or writes your tables, a secret sent to another server, requests to addresses decided at run time, your rows next to mail or another server, and a trigger (which runs in the database, outside every script's declared reach). `--json` has the list as `look`.

None of this is the author's description: it is read from the `[effects]` of the scripts, which `kumi check` holds their SQL to and the server holds them to. What a component cannot do, whoever wrote it, is what no script can: reach a host, a table or a secret its spec does not declare ([security.md](security.md)). Its `schema.sql` may only define tables, indexes, views and triggers, and its `seed.sql` may only add rows to the tables it brings (`E050` otherwise): no statement of a component changes a row or a table of yours on the way in. What the screen cannot tell you is what a script does *within* its reach, such as which rows of a table it may write it changes: that is in its `body.rs` and its queries, and the list says which to open first.

## Diagnostics

| Code | Meaning |
|---|---|
| `E050` | The component cannot be read: no such component, a repository that cannot be fetched, a manifest that is not valid, a file or a symbolic link a component may not bring, a statement in `schema.sql` that defines nothing or in `seed.sql` that is no row of its own tables, a secret the manifest does not describe, a format this kumi does not read. |
| `E051` | The component is already in the app. |
| `E052` | The component has no files for the app's database. |
| `E053` | Something it brings is already there: a script, a table or an index, a partial, a static file, a route, a job name. Both sides are named. |
| `E054` | The app lacks what the component expects: a table or a column under `[expects]`, or the layout its pages use. |
| `E055` | With the component in it, the app does not pass `kumi check` or a test. The app was not touched. |
| `E056` | Update: a file, or a statement of the schema or seed file, was changed in the app and upstream. Both versions were written out; settle it by hand and update again with `--keep`. |
| `E058` | A parameter the component must be told (`--set name=value`) is missing, is not one it has, or does not fit: no such table, a table without an integer primary key `id`, a column that is not a text column of it. |
| `E057` | The lock and the app do not agree: the app has no such component, the reference copy is gone or was edited, `--keep` names a file that is not the component's, the version found is older; or the app changed while the copy was being verified. |

Exit code 0: added or updated (or, with `--dry-run`, it could be; or there was nothing newer). 1: refused, nothing written. 2: the command could not work at all (no app here, no component named).
