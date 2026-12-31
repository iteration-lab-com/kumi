# Slice: overview

`GET /`, table `announcements`. The first screen after signing in: four numbers and the notes the team should see. Read [SPEC.md](../SPEC.md) first. This replaces the foundation's placeholder at `/`.

## The page

- Title: Overview.
- Four KPI cards. The number itself has the `data-testid`:

| `data-testid` | Number |
|---|---|
| `kpi-announcements` | all announcements |
| `kpi-pinned` | those that are pinned |
| `kpi-today` | those posted in the last 24 hours |
| `kpi-members` | people in `users` |

- The form `announcement-form`: `title` (required), `body` (optional, up to 500 characters), `pinned` (a checkbox).
- The announcements, each `data-testid="announcement-item"`: title, body, who posted it and when, and a badge when it is pinned. Pinned ones come first, then the newest.

## Behaviour

- Posting shows the new announcement and raises the numbers.
- **The page keeps itself up to date.** When someone posts in another tab, the numbers and the list change within 3 seconds, without the page being reloaded. A push from the server or a poll every two seconds or less both do. What someone is typing into the form is not lost by it.
- A blank title is refused as SPEC.md says.

## Checked in the browser

Ada posts a pinned announcement: it appears, and `kpi-announcements`, `kpi-pinned` and `kpi-today` each go up by one. It is there after a reload, and `kpi-members` is at least 3. She posts another; a second open tab shows it, and the new number, without being touched.
