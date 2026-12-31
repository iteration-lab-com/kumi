# The helpdesk app

The benchmark's second app, for tasks that run on their own and for many at the same moment (`run.py --together`). A support desk for several organizations: tickets, replies, internal notes, tags, canned responses, service levels, three roles.

| Here | What |
|---|---|
| `app.json` | what the harness knows about the app |
| `helpdesk_common.py` | hidden: the rows every task adds, and the checks that the app still does what `app/SPEC.md` says |
| `app/` | what a stack implements (`SPEC.md`, `schema.sql`, `gen_seed.py`) and the four implementations: `kumi`, `express`, `hono`, `rails` |
| `stacks/<stack>/` | what the harness needs per stack (`stack.json`) and the project's `AGENTS.md` |

The invoice app's implementations live in `bench/compare`, because they are also measured there. This app is not: no figure about its speed is published, so its implementations are here, and `compare` in `app.json` is the path to them.

The tables for every task are in the schema from the start: no task needs a migration, so what many agents do at once meets in the code, not in a migration number. The tasks are `tasks/hd-*`. All are `additive`: each adds one endpoint and leaves the answers of the others alone.
Each has a reference solution per stack, which proves that its hidden checks can be passed there. The reference solutions carry no tests beyond what the stack demands, and say nothing about merge conflicts: they were written one by one, not by agents at the same moment.

The tasks are a suite of their own, `helpdesk`: a run that names neither tasks nor a suite does not include them. `--suite v2` takes every task there is, so add `--apps helpdesk` or `--apps invoice` to it.

```
python3 bench/agents/run.py --list --apps helpdesk --suite v2
python3 bench/agents/run.py --verify --apps helpdesk --suite v2
```
