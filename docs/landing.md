# Landing: bringing branches together by contract

```
kumi land            # bring the current branch onto the repository's main branch
kumi land staging    # ... onto another local branch
kumi land --check    # decide and verify, move nothing
kumi land --json     # the decision as one JSON object, for whatever runs many agents
```

`kumi land` is a merge that knows what a Kumi app is. It runs in the app's folder, in a git repository, on the branch that holds the work. Nothing is pushed and no remote is needed: it works in a repository that has never had one.

## Why a merge by text is the wrong tool here

Git merges lines. Two branches conflict when they touched the same lines, and they merge silently when they did not, whether or not the result still works. For a Kumi app both halves are wrong:

- Two branches that each append a table to `schema.sql`, or each add `migrations/0007_*.sql`, did nothing that conflicts, and git stops on the first and lets the second through with two migrations of one number.
- A branch that drops a column and a branch that adds a script reading it touch different files. Git merges them, and the result does not pass.

A Kumi app gives a better unit than the line. Scripts never call each other and share no code, so a change to one script cannot break another except through what they both stand on: the schema, a route, a job's name, a layout. And every check, build and test result is stored under a hash of its inputs, so proving a merged tree sound costs the shards whose inputs changed and nothing else.

## What `land` does

1. **Works out what each side changed** since the branch began, from the two commits and the commit they share: which scripts were changed, added or removed (a script is its folder; git's blob ids are the content hashes), and which app-wide files: `schema.sql`, the seed, migrations, layouts, static files, `kumi.toml`.
2. **Decides whether the two sides conflict** (the codes are below). A conflict stops here, before anything is merged, and says what each side did and what to do.
3. **Builds the merged tree** with git's own three-way merge (`git merge-tree`), in the object store: no checkout is touched. Then it settles the two things text merging gets wrong for a Kumi app:
   - *Migrations.* When the target gained migrations since the branch began, the branch's new ones take the numbers after the target's highest. A migration that has landed may already have run on a real database, so it keeps its number, and the newcomer moves.
   - *SQL files both sides added statements to.* Where git reports a conflict in `schema.sql` or the seed file, the file is merged statement by statement: the target's file, without the statements the branch removed, with a definition the branch changed put in its place, and with the statements the branch added at the end.
   - *The components' lock.* `components.lock` is a list of components: two branches that each ran `kumi add` both wrote the end of it, and neither is wrong. It is combined component by component, and when a branch's migration was renumbered, the lock's record of it follows. A component both sides added or updated in different ways is `E306`, with its name.
   Whatever it settled it prints (`settled[E304]`, `settled[E302]`, `settled[E306]`) and writes into the commit message.
4. **Verifies the merged tree**: `kumi check` and `kumi test` on it, in a checkout of its own under the repository's `.git` folder (`.git/kumi-land/`). That includes the proof that the migrations, run in order, give exactly the merged `schema.sql`. Shards whose inputs are the ones a pass is on record for do no work, wherever that pass was earned: in the author's own checkout, or by an earlier landing. The output says how many shards were verified now and how many were known already.
5. **Moves the target branch**, only then, by one compare-and-swap: the branch moves to the new commit if it is still where it was when the merged tree was made, and not at all otherwise. The new commit has two parents (where the target was, and the branch), and its message lists the scripts landed.

```
$ kumi land
kumi land: `add-refunds` onto `main` (they parted at 04ea39dd7a)
  this branch: 1 script added (billing/refund)
  main since: 2 scripts changed (invoices/send, invoices/void); 1 script added (customers/merge)
  verified: 301 scripts in 12 shards · 1 shard compiled and tested for this landing, 11 known already · 1204 tests on record · 1327 ms
kumi land: ok · landed as c0c41989e8 · `main` a15c11af10 → c0c41989e8 · nothing was pushed · total 1690 ms
```

The branch is left as it is, and so is its checkout. To go on working from what landed: `git merge main`, which is a fast-forward.

`land` is the same on both databases. On a `database = "postgres"` app the verification is the app's ordinary check and tests against the PostgreSQL server; the suite lands two branches of such an app, each with a new table, an index, a migration of the same number and a script, and runs the landed app's tests on the server (`crates/kumi/tests/land.rs`).

## Conflicts

Each is printed with its code, the file, what each side did, and what to do. `main` below stands for the target.

| Code | Meaning | What to do |
|---|---|---|
| `E300` | Files of the app are not committed (changed, or new under `scripts/`, `migrations/`, `layouts/`, `static/`). They are not part of the branch and would stay behind. | Commit them, or put them aside. |
| `E301` | The same script was changed on both sides (or added by both, or changed by one and removed by the other), and the results differ. | A script has one author at a time: `git merge main`, settle that script's folder by hand, `kumi test <script>`, commit, land again. |
| `E302` | Both sides changed the definition of the same table, index, view or trigger in `schema.sql`. Changes to different tables are combined, not refused. Or, in `schema.sql` or the seed file: a statement that is gone on both sides while each side has a new statement the other lacks, which is one statement edited two ways (a seed row, a function); both new statements are named. | `git merge main`, write the one definition both need, replace the branch's migration with `kumi migrate new`, test, commit, land again. For a statement edited two ways: land one side, bring the other up to it by hand (`git rebase main` or `git merge main`), settle the file so it holds the one statement both need, commit, land again. |
| `E303` | A table a script reads or writes was changed on the other side, and the script no longer passes. Reported with the check's own diagnostic (for example `E101 no such column`). Either direction: the branch's script against the target's schema, or a script on the target against the branch's schema. | `git merge main`, fix the script against the schema as it is now, commit, land again. |
| `E304` | A migration that existed when the branch began was changed or removed on both sides. (Two *new* migrations with one number are not a conflict: the branch's is renumbered.) | Take the target's version of the file and put the change in a new migration. |
| `E305` | A route, or a job's name, is claimed by two different scripts once both sides are together. | Give one of them another route or name. |
| `E306` | Another file (`kumi.toml`, a layout, a file outside the app) was changed on both sides and git could not combine the two versions. | `git merge main`, settle the file, commit, land again. |
| `E307` | The target could not be moved: it moved while this landing was being verified, or it is checked out somewhere with uncommitted changes to the files being landed. Or the files that were verified are not the files of this landing: something changed the landing's checkout under `.git/kumi-land/` while it was being verified (it is compared with the merged tree once more before the commit is made). | Land again; in the second case commit or put aside the changes in that checkout first. |
| `E310` | The merged app does not pass `kumi check`, for a reason none of the above explains. The check's diagnostics follow. | `git merge main`, `kumi test`, fix, commit, land again. |
| `E311` | The merged app passes the checks and fails a test. The failure follows. | The same. |

`E303`, `E310` and `E311` are found by verifying, the others by comparing what the sides changed. In every case the exit code is 1 and the target has not moved. Exit code 2 means `land` could not work at all: no repository, no such branch, a git older than 2.38.

Changes to different scripts never conflict, also when the scripts are in the same shard and also when git would have merged or refused them: only the script's folder as a whole is looked at.

## Why it is safe

- **Nothing moves before the merged tree has passed.** What is verified is the exact tree that becomes the commit, not the branch and not an approximation of the merge.
- **The move is atomic and conditional.** It is `git update-ref <target> <new> <old>`: if anything else moved the target in the meantime, the update fails and the landing reports `E307`. When the target is checked out in some worktree, that checkout is moved with it the way a fast-forward does (`git merge --ff-only`), and git refuses if that would overwrite uncommitted work there.
- **A pass is only ever remembered under the hash of what passed.** "Known already" means the same shard source, bodies, schema, seed, invariants, runtime and CLI: the guarantee the build cache gives everywhere else ([how-it-works.md](how-it-works.md#the-build-driver)).
- **History is only added to.** `land` creates one commit and moves one local branch forward to it. It never rewrites a commit, never deletes a branch, never touches a remote.
- **One landing at a time per target.** Landings onto one branch take turns (a file lock under `.git/kumi-land/`, which the system frees when a landing dies and keeps while one is only stopped); a landing that waited starts over from where the branch is by then.

What it does not prove: anything the checks and tests do not. Two scripts that are each correct and together mean something nobody intended (both now send the customer a mail) land without a word. And files outside the app's folder are merged by git as text and verified by nothing.

## Many agents on one repository

Each agent works in a checkout of its own, on a branch of its own. `git worktree add ../work-17 -b work-17 main` gives it one in a moment, and the build cache is shared by every checkout on the machine, so the new checkout compiles nothing it has seen before.

```
kumi new billing/refund ...      # write the script
kumi test billing                # its shard
git add -A && git commit -m "Refunds"
kumi land                        # onto main; or `kumi land --check` to ask first
```

- An agent that changed one script lands in about the time of `kumi test` for one shard, and never rebases: the merge is made against the target as it is at that moment.
- Agents that touch different scripts cannot get in each other's way, whatever order they land in.
- When a landing is refused, the conflict names the script or the table and the other side's change. The fix is always the same shape: `git merge <target>`, settle the one thing, test, commit, land again.
- For an orchestrator, `kumi land --check --json` answers "can this branch land now" without moving anything, and `kumi land --json` reports what happened:

```json
{"branch":"work-17","target":"main","base":"61239a7…","branch_commit":"c57c466…","target_commit":"61239a7…",
 "branch_changes":{"scripts_changed":["g07/s183"],"scripts_added":[],"scripts_removed":[],"app_wide":[],"other_files":[]},
 "target_changes":{"scripts_changed":[],"scripts_added":[],"scripts_removed":[],"app_wide":[],"other_files":[]},
 "conflicts":[],"resolved":[],
 "verify":{"ok":true,"scripts":300,"shards":12,"shards_verified":1,"shards_known":11,"units_compiled":2,"units_cached":23,"tests_passed":1200,"ms":1193},
 "can_land":true,"landed":true,"commit":"3dbe2a7…","note":"`main` moved from 61239a777f to 3dbe2a7c1e; nothing was pushed","ms":1500}
```

  A conflict is an object with `code`, `file`, `message`, `ours` (this branch), `theirs` (the target) and `fix`. Human-readable lines go to standard error; standard output holds the one JSON line.

Measured on a generated app of 300 scripts in 12 shards (`bench/gen_scale.py`), on a 10-core Apple M4 laptop that was running other work, with a debug build of `kumi` at low priority, two rounds of three runs: landing a branch that changed one script took **1.5 to 1.8 s** (1.50, 1.57, 2.40 and 1.67, 1.69, 1.77 s) when its shard had not been verified before, of which 1.2 to 1.4 s is checking and testing that one shard; and **0.6 to 0.8 s** (0.62, 0.62, 0.63 and 0.83, 0.83, 1.11 s) when the author had already run `kumi test` on the branch, in which case no shard does any work. The timings of a laptop are rough: read them as "about the cost of testing one shard", not to the tenth of a second.

## Beside GitHub, not through it

Merging does not have to happen where the code is hosted. With `land`, the repository on your machine (or on the machine your agents share) is where branches come together and where it is decided that the result is sound. A remote is then for what it is good at:

- **a copy elsewhere**: `git push origin main` whenever you choose;
- **the place deploys start from**: a push to `main` triggers the build, as before;
- **review, when you want it**: a branch can still be pushed and opened as a pull request. `kumi land --check` is then a good required check, and landing can remain the way the branch gets onto `main`.

If the hosting service is down, nothing above the last bullet is affected: agents keep landing, and `git push` catches the remote up afterwards. `land` never pushes, so what leaves the machine stays your decision.

## Limits

- **git 2.38 or newer** (`git merge-tree --write-tree`).
- **One app per landing.** In a repository with several apps, `land` verifies the app it was run in. The rest of the repository is merged as text.
- **The current branch, committed.** `land` lands commits. It does not commit for you, and it refuses when files of the app are not committed.
- **SQL files are merged by statement only where git reported a conflict**, and by a splitter that knows strings, comments, dollar quotes and a trigger's `BEGIN ... END`, not by a SQL parser. The result is then checked like everything else: a wrong merge fails `kumi check` and nothing moves.
- **A migration both sides have with the same name and the same bytes is one migration.** It was picked from one side onto the other, so it lands once, under the number the target has it at.
- **A landed migration's number is final; a branch's is not.** After a renumbering the branch still has the old file name until it merges the target.
- **No hooks of its own, no signing.** The landing commit is made with `git commit-tree`, with the identity git is configured with. A checkout of the target that follows it does run that checkout's `post-merge` hook.
- **Not a hosting service.** There is no review screen, no permissions and no queue across machines: `land` serves the agents and people who share one repository on one machine.
