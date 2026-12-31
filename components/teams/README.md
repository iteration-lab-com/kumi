# teams

Teams for a Kumi app: a signed-in user creates a team and owns it, invites others by mail, and each member has a role. The files are yours now: this folder (`components/teams/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `teams/list` | `GET /teams` | The caller's teams with their role in each, and the form that creates one. |
| `teams/create` | `POST /teams` | Creates a team. The caller is its owner. |
| `teams/show` | `GET /teams/:id` | A team's members; for its owner and admins also the open invitations and the form that invites. Members only: to anyone else the team is not found. |
| `teams/invite` | `POST /teams/:id/invitations` | Mails an invitation: a link good for seven days and one use. Owner and admins. |
| `teams/join` | `GET /join-team?token=…` | Where the link leads: names the team and holds the button. |
| `teams/accept` | `POST /join-team` | Joins the team with the role the invitation gives, and uses the invitation up. |
| `teams/revoke_invitation` | `POST /teams/:id/invitations/:invitation/revoke` | Takes an open invitation back. Owner and admins. |
| `teams/set_role` | `POST /teams/:id/members/:user_id/role` | Makes a member an admin or an admin a member. The owner only. |
| `teams/remove_member` | `POST /teams/:id/members/:user_id/remove` | Removes someone, or leaves. The owner removes anyone but themselves; an admin removes members; anyone but the owner may leave. |

Tables (at the end of `schema.sql`): `teams`, `team_members` (role `owner`, `admin` or `member`; one row per user and team), `team_invitations`. A development team in the seed file (user 1 owns it, user 2 is in it).

## After adding

1. **Set `SITE`** at the top of `scripts/teams/invite/body.rs` to the address your app is served at: the link in the mail starts with it. How mail is delivered is the server's setting (`KUMI_MAIL`); under `kumi serve` it is printed.
2. **Link to `/teams`** from your layout.
3. **Give something to a team.** The component knows who is in which team; what a team shares is your app's. Add `team_id` to those tables and ask about membership in the scripts that touch them (below).

## Asking whether the caller is in a team

Scripts share no code, so a script that works on a team's rows holds the question itself. In its `spec.toml` (with `"team_members"` under `read`):

```toml
[query.me]
sql = "SELECT role FROM team_members WHERE team_id = :team_id AND user_id = :user_id"
args = { team_id = "int", user_id = "int" }
returns = "one?"
```

and in its `body.rs`, before anything else:

```rust
let Some(me) = cx.db.me(input.team_id, cx.actor.id)? else { return Err(Error::NotFound) };
if me.role == "member" { return Err(Error::Forbidden); }      // only where the action is for owner and admins
```

Answer "not found" to someone outside the team, not "forbidden": whether a team exists is not theirs to learn. Every script here does exactly this; `teams/show` is the shortest to read.

## How it works

- **Roles are rows, not session roles.** `cx.actor.role` is as old as the session; a role in `team_members` is read on every call, so removing someone or changing their role takes effect at once.
- **A team has exactly one owner**, and every script that writes memberships says so as an invariant, which the property test holds it to. There is no script that hands ownership over: write one if you need it, and keep the invariant.
- **The token is in the address of a page** (`GET /join-team?token=…`), because a mailed link can be nothing else. What that costs and what bounds it: an address is written to the access log of whatever stands in front of your server, and stays in the browser's history; it is *not* sent on to other sites, because every answer of a Kumi server carries `Referrer-Policy: same-origin` and the page links nowhere outside. The token works once, for seven days, and only for someone who is signed in. If your proxy's logs are read by people who should not be able to join teams, strip the query string of `/join-team` from them.
- **An invitation is a token in a link.** The token is 32 hex characters from `cx.rng.token()` (on a server, 128 bits read from the operating system); only its SHA-256 is stored, so the database never holds a link that works. Whoever has the link and is signed in may join once: the mail address it was sent to is where it went, not a check. If only that address may join, compare it with your users table in `accept/body.rs`.
- **Members are shown as "user 7".** The component does not know your users table. Join it in the `members` query of `teams/show` to show names: `JOIN users u ON u.id = team_members.user_id`.
- **The view asks no questions.** Which buttons a member's row shows is decided in the `members` query (`can_remove`, `can_promote`, ...), and the actions decide again when they are called: a hidden button is a courtesy, the check in the body is the rule.

## What is safe to change

- Names of roles and what each may do (the `CHECK` in `schema.sql` with a migration, the conditions in the bodies, the flags in the `members` query), how long an invitation is good for (`DAYS`), every text of the mail and the pages.
- Adding `REFERENCES users (id)` to `team_members.user_id` (with a migration), when your users table is called that.
- Deleting a team: not here, because what it means depends on what your app gave to teams. Write it as a script that removes the team's rows of your own tables first.

Keep: the membership check at the top of every script that takes a team's id, the one-owner invariant, the token's hash (never store or log a token), and the examples that prove each.
