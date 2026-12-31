# Slice: team

`GET /team`, table `team_invites`, and `users` to read. Who is in the workspace, and who has been invited. Read [SPEC.md](../SPEC.md) first.

## The page

- Title: Team.
- One list of the people in `users` and the invites. A row is `data-testid="member-row"` with `data-role="admin"`, `"member"` or `"viewer"`: the e-mail, the name of someone who has an account, the role as a badge (`data-testid="role-badge"`), and a badge "Invited" on an invite.
- Four filter pills: `team-filter-all`, `team-filter-admin`, `team-filter-member`, `team-filter-viewer`.
- The form `team-invite-form`: `email` (required), `role` (a select with `admin`, `member`, `viewer`).

## Behaviour

- **An admin and a member may invite. A viewer may only look.** A viewer's page has no `team-invite-form`; in its place `data-testid="team-readonly"` says so. The server refuses the invite of a viewer who sends it anyway with `403`, before it looks at anything else, and stores nothing.
- An e-mail that is malformed, has an account or is already invited is refused as SPEC.md says. No mail is sent.

## Checked in the browser

Ada sees the three accounts with their roles, and the filter for viewers shows Claire and not Ben. She invites someone, who is listed with their role after a reload. Ben can invite too. Claire sees the team and `team-readonly`, but no form. Then the request that Ada's form sent is sent from Claire's page, with Claire's session: it is answered with `403`, and nobody new is on the list.
