# Slice: activity

`GET /activity`, table `activity_events`. What happened, as it happens. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Activity.
- The form `activity-create-form`: `kind` (a select with `deploy`, `alert`, `note`), `message` (required, up to 280 characters).
- Four filter pills: `activity-filter-all`, `activity-filter-deploy`, `activity-filter-alert`, `activity-filter-note`.
- The events, the newest first, each `data-testid="activity-item"` with `data-kind="deploy"`, `"alert"` or `"note"`: the kind as a badge in a color of its own, the message, who logged it and when.

## Behaviour

- **The stream keeps itself up to date.** An event logged in another tab appears at the top within 3 seconds, without the page being reloaded, and only if the chosen filter includes it. A push from the server or a poll every two seconds or less both do. What someone is typing into the form is not lost by it.
- A blank message and an unknown kind are refused as SPEC.md says.

## Checked in the browser

Ada logs a deploy and then an alert: both are there after a reload, the alert first. Each filter shows its own kind and no other. She logs a note, and a second open tab shows it without being touched.
