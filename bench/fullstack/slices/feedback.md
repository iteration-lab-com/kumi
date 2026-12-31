# Slice: feedback

`GET /feedback`, table `feedback_items`. What customers ask for, and how many want it. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Feedback.
- The form `feedback-form`: `title` (required), `details` (optional, up to 1000 characters).
- Four filter pills: `feedback-filter-all`, `feedback-filter-open`, `feedback-filter-planned`, `feedback-filter-shipped`.
- The ideas, each `data-testid="feedback-item"` with `data-status="open"`, `"planned"` or `"shipped"`: the title, the details, the status as a badge, and
  - `feedback-votes`: the number of votes;
  - `feedback-upvote`: the button that adds one;
  - buttons that set the status to one of the two others: `feedback-set-open`, `feedback-set-planned`, `feedback-set-shipped`.
- The idea with the most votes comes first; among equals the newest.

## Behaviour

- A new idea is open and has 0 votes.
- Every click on Upvote adds one vote, also a second one by the same person. Votes given at the same moment all count.
- A blank title is refused as SPEC.md says.

## Checked in the browser

Ada submits two ideas and upvotes one twice: it shows 1, then 2, and still 2 after a reload. She sets it to planned. Each filter then shows the ideas of that status and no other.
