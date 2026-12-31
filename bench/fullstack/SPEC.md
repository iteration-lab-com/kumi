# Pulseboard

A small workspace for a team: ten screens behind a sign-in, one SQLite database, server-rendered pages with forms that work and look finished. It is built from an empty project in two stages, in any web framework:

1. **The foundation** ([foundation.md](foundation.md)), by one developer: accounts, sign-in, the shared shell and its stylesheet.
2. **The ten slices** ([slices/](slices/)), by ten developers at the same time, each on a branch of the finished foundation. A slice is one screen from the table to the page, with its tests.

This page is what both stages share. `AGENTS.md` in the project says how things are done in its framework. Where this page is silent, do what is usual in that framework.

## What is checked

A real browser (Chromium, 1280×720, for the shell also 390×844) opens the running app and uses it like a person: it signs in through the form, fills in fields, clicks buttons, reloads, opens a second tab. It finds things by the `data-testid`s and field names written here and in the slices, so **those are exact**. Every page has to:

- answer `200` to a signed-in person, and send anyone else to `/login`;
- be styled as described below, fit the window without scrolling sideways, and mark its own link in the sidebar;
- put no error on the console and leave no exception uncaught.

What was created is still there after a reload. The browser starts from a new database and creates what it needs through your forms.

## The screens

| Slice | Route | Its own table | Sidebar link |
|---|---|---|---|
| `overview` | `/` | `announcements` | `nav-overview` |
| `board` | `/board` | `board_cards` | `nav-board` |
| `tasks` | `/tasks` | `work_tasks` | `nav-tasks` |
| `projects` | `/projects` | `projects` | `nav-projects` |
| `labels` | `/labels` | `labels` | `nav-labels` |
| `team` | `/team` | `team_invites` | `nav-team` |
| `feedback` | `/feedback` | `feedback_items` | `nav-feedback` |
| `milestones` | `/milestones` | `milestones` | `nav-milestones` |
| `activity` | `/activity` | `activity_events` | `nav-activity` |
| `settings` | `/settings`, `/settings/export.csv` | `workspace_settings` | `nav-settings` |

## A slice stands alone

Every slice has to work on the foundation by itself **and** together with the nine others, which are being written at this moment.

- It reads and writes only its own table. The one shared table is `users` (with `sessions`, where the framework keeps sessions in a table), and no slice changes it.
- It adds files named after itself (its migration, routes, handlers, views, styles, tests) rather than lines in shared ones. The shell, its navigation and the shared stylesheet are finished: do not edit them. What the shared classes lack goes into the slice's own stylesheet, under class names that start with the slice's id.
- It assumes no other slice: no links to their data, no shared helper to be agreed on.
- Its table starts empty, and the page says so in a friendly line. No sample rows.

## People and sign-in

Three accounts exist as soon as the server runs on a new database. Starting it again does not add them twice.

| E-mail | Name | Role | Password |
|---|---|---|---|
| `ada@pulseboard.dev` | Ada | `admin` | `pulseboard-demo` |
| `ben@pulseboard.dev` | Ben | `member` | `pulseboard-demo` |
| `claire@pulseboard.dev` | Claire | `viewer` | `pulseboard-demo` |

`users` holds at least the e-mail, the name, the role and a hash of the password (never the password). The session is a cookie that scripts cannot read. Whether it names a row of a `sessions` table or is the framework's own signed session is up to the framework's custom.

Only the slice `team` treats roles differently. Everything else is open to all three.

## Requests

- `GET /health` answers `200` without a session.
- Pages are at the routes above. **The addresses your forms and buttons send to are your choice**; `POST /login` and `POST /logout` are the exceptions.
- A refused input is answered with the status `422`, and the page shows why next to the form in an element with `data-testid="form-error"`. The check is the server's: `required` and other attributes of the browser are welcome in addition, but do not count.
- Someone whose role does not allow an action gets `403` from the server, whatever the page showed them.
- A form or button that worked leaves the person on the same screen, with the result visible, without a manual reload.
- Texts are trimmed; a required text is 1 to 120 characters unless a slice says otherwise. Text that people typed is always escaped.

## Look

Dark, calm and dense enough for work. System fonts, no web fonts, no images needed.

| Token | Value | For |
|---|---|---|
| background | `#0b0f17` | `body` |
| surface | `#131a26` | cards |
| border | `#1f2937` | 1px lines around cards, inputs and tables |
| ink | `#e5e7eb` | text (`color` of `body`) |
| muted | `#9ca3af` | secondary text |
| accent | `#38bdf8` | primary buttons, the active link, focus |
| success | `#10b981` | done, progress |
| warning | `#f59e0b` | attention |
| danger | `#fb7185` | errors, delete |

- Font: `Inter, system-ui, sans-serif` at 14 to 15px, headings heavier and not much larger, radius 8 to 12px, spacing in steps of 4px.
- No control keeps the browser's own look: buttons, inputs, selects and links are all styled, with a visible focus ring and a hover state.
- Color is never the only sign: a status is also a word.

The shared stylesheet has these classes. The foundation writes them, the slices use them:

| Class | What it is |
|---|---|
| `card` | a surface: background, border, radius, padding |
| `grid` | cards side by side that wrap (`auto-fill`, at least 260px each) |
| `stack`, `row` | children below each other, or beside each other and wrapping, with a gap |
| `page-header` | the row with the page's title and a muted sentence |
| `form-row` | the fields and button of a form beside each other, wrapping when narrow |
| `field` | a label above its input |
| `btn`, `btn-primary`, `btn-ghost`, `btn-danger`, `btn-small` | buttons (also on links); a bare `button`, `input`, `select` and `textarea` is styled too |
| `badge`, `badge-info`, `badge-success`, `badge-warning`, `badge-danger` | a small rounded word |
| `pills`, `pill` | a row of filter links; the chosen one has `aria-current="true"` |
| `table` | a table across the card, with quiet lines between rows |
| `progress` | a progress bar: `<div class="progress" role="progressbar" aria-valuenow="60" …>` whose first child is the filled part, as wide as the value in percent |
| `muted`, `error`, `empty` | secondary text, an error message, the line shown when a list is empty |

## The shell

Every page but `/login` is inside it.

- `data-testid="sidebar"`: 240px wide at the left edge, with the name Pulseboard and the ten links below each other, each with the `data-testid` of the table above. The link of the current page has `aria-current="page"` and looks chosen.
- On a window narrower than 720px the sidebar moves above the page as a compact menu, and nothing is wider than the window.
- `data-testid="current-user"`: who is signed in, at least the role (`admin`, `member` or `viewer`).
- `data-testid="logout"`: the button that posts to `/logout`.
- `data-testid="page-title"`: the `h1` of the page. There is exactly one.

## Test ids and names

- A form's `data-testid` is on the `<form>` (or an element around it). Its fields are found by `name`, its button is the submit button. Forms are on the page, not behind a button or in a dialog.
- A row, card or item has its `data-testid` on the element that contains everything of it: its text and its own buttons. A state is said in a `data-…` attribute on that same element (`data-status="done"`), besides being visible.
- An element that shows a count contains that one whole number and no other.
- A color or a progress is drawn, not only written: `background-color` is the chosen color, the filled part is as wide as the value.
- Lists show the newest first, unless a slice says otherwise, and at least the newest 100.

## Done means

- The project's `./check.sh`, `./test.sh` and `./build.sh` pass, and `PORT=4100 DB=/tmp/pulseboard.db ./run.sh` serves the result.
- What you added has tests: the success, each refusal, and that a signed-out visitor does not get in.
- The work is committed on your branch.
