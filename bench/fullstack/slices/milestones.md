# Slice: milestones

`GET /milestones`, table `milestones`. The dates the team works towards, as a timeline. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Milestones.
- The form `milestone-create-form`: `title` (required), `due_date` (an `<input type="date">`, required), `progress` (a whole number from 0 to 100).
- The milestones along a vertical line, the earliest due date first. One is `data-testid="milestone-item"` with `data-status="open"` or `"done"`:
  - the title;
  - the due date in words people read, in `<time data-testid="milestone-due" datetime="2027-03-15">`;
  - `milestone-progress`: the progress bar of SPEC.md, with `aria-valuenow`;
  - the button `milestone-toggle`, which completes the milestone, or opens it again.

## Behaviour

- Completing changes the status and how the milestone looks. Its progress keeps the number it was given.
- A milestone that is open and past its due date has a badge "Overdue".
- A blank title, a date that does not exist and a progress outside 0 to 100 are refused as SPEC.md says.

## Checked in the browser

Ada creates one milestone for June 2027 and then one for March 2027: March comes first, has the right `datetime`, and a bar filled to 45 %. She completes it, which lasts through a reload, and opens it again, which lasts too.
