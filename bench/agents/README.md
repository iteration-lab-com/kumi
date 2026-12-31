# Agents on the same tasks, stack by stack

Kumi's claim is that coding agents build correct software faster on it than on conventional stacks. Requests per second do not test that. This folder does: the same task is given to a coding agent on each stack, for each model, and the harness measures whether the task was solved, how long it took and what it cost.

It is meant to be useful to people who do not care about Kumi: the tasks, the hidden checks and the harness say nothing about Kumi, and adding a stack or a tool is a folder or a small file.

| Here | What |
|---|---|
| `run.py` | the harness: the matrix of tasks, stacks, models and attempts; budget; resume; reports |
| `dev.py` | for whoever writes a task: work in a copy of its starting state, see what the hidden checks say |
| `tasks/` | the tasks: a prompt, hidden checks, reference solutions, sometimes a planted starting state |
| `apps/<app>/` | what the benchmark adds to an app of [`bench/compare`](../compare/README.md), per stack |
| `swarm_viz.py` | a round of the second mode as replay data and as a video |
| `bench_agents/` | sandbox, working copies, judge, runners, report (Python standard library) |
| `prices.json` | token prices, each with the provider's page it was read from and the date |
| `results/` | one folder per run: `attempts.jsonl`, `gaps.jsonl`, `report.md`, `summary.json`, `charts/` |

## Running it

Needs Linux, Python 3.11 or later, `git`, [bubblewrap](https://github.com/containers/bubblewrap) (`bwrap`) with unprivileged user namespaces, what each stack needs (see [bench/compare](../compare/README.md#running-it)), and the agent tools you want to measure.

```
python3 bench/agents/run.py --list
python3 bench/agents/run.py --verify                       # prove the tasks; no agent, no cost
python3 bench/agents/run.py --models codex:gpt-6-luna --attempts 3 --budget 40
python3 bench/agents/run.py --tasks payments,copy-lines --stacks kumi,rails --models claude:claude-sonnet-5-5,codex:gpt-6.2-sol@high
python3 bench/agents/run.py --order model --attempts 2 --login codex --models codex:gpt-6-luna,claude:claude-haiku-5-5
python3 bench/agents/run.py --estimate --models claude:claude-opus-5-5 --attempts 3
python3 bench/agents/run.py --report --out bench/agents/results/2026-12-03
python3 bench/agents/run.py --report --out bench/agents/results/2026-12-04-kumi-short-guide --beside bench/agents/results/2026-12-03
python3 bench/agents/run.py --report --out bench/agents/results/2026-12-05-kumi-pass3 --beside bench/agents/results/2026-12-03 --beside bench/agents/results/2026-12-04-kumi-short-guide
python3 bench/agents/run.py --help
```

A model is written `runner:model-id`, with `@effort` after it where the tool has such a setting.

| Option | Meaning |
|---|---|
| `--tasks`, `--stacks`, `--apps`, `--models` | comma-separated; the default is everything in `--suite` (models have no default) |
| `--suite v1\|v2\|v2-new` | task suite when `--tasks` is omitted: `v1` (default, original 15 tasks), `v2` (all 30 tasks: `v1` + 15 expanded tasks covering state transitions, PATCH updates, multi-filter search, CSV export, tagging, customer merge, audit trails, discounts, recurring templates, HTML form re-render flows, signed webhooks, revenue reports, invoice splitting, cloning, and multi-role RBAC), or `v2-new` (only the 15 new tasks) |
| `--attempts N` | every cell of the matrix (task, stack, model) is attempted N times. Agents are not deterministic, so success is reported as k of N and every attempt is kept |
| `--budget D` | a hard stop on dollars for the results folder: before each attempt the harness adds up what has been spent and stops when what is left could not pay for one more attempt of that model. An estimate is printed before the first attempt (`--estimate` prints it and stops) |
| `--attempt-usd D` | the most one attempt may cost (default 2.00): passed to tools that enforce it, and what an attempt of unknown cost is counted as |
| `--timeout S`, `--max-steps N`, `--max-turns N` | the limits of one agent run, the same for every stack: wall time (default 1800 s), actions counted by the harness (default 200), the tool's own turn limit where it has one (default 250) |
| `--memory-mb M`, `--cpu-seconds S` | the quota of one agent run, all its processes together, the same for every stack: memory (default 8192 MB) and CPU time (default 3600 s). See "The sandbox" |
| `--order cell\|model` | `cell` (default): every model on one cell of the matrix before the next cell. `model`: one model through the whole matrix before the next; with `--attempts N`, every model's first attempts before anyone's second |
| `--limit-wait S` | how long to wait before trying again when a provider says its usage or rate limit is reached (default 300 s). See "When a provider says not now" |
| `--login [RUNNERS]` | let a runner use its tool's stored login when no key is in the environment. Alone: every runner; `--login codex`: only the runners named |
| `--beside DIR` | with `--report`: an earlier results folder to show beside this one, in a table per model and as bars of their own in every chart; give it once per earlier run, and each stack's rows and bars are in the order the runs were made. Kept in `run.json`, so later reports of the folder show it too. For a run that changed something and ran only some of the stacks again |
| `--count-rounds` | count the check rounds of every attempt, and its calls of a framework's `docs` command, again from the transcripts in `<out>/attempts` and write them into `attempts.jsonl` (for a run made before they were counted) |
| `--out DIR` | the results folder (default `results/<today>`) |
| `--work DIR` | where images and working copies live, outside the repository (default `~/.cache/kumi-bench-agents`; `--clean` empties it) |
| `--cpus N` | hardware threads the run may use (default a third of the machine's) |

**Resuming.** Results are appended to `attempts.jsonl` as attempts finish. A finished attempt is never run again: give the same command to continue a run that stopped (a budget that ran out, an interrupt, a reboot). `run.json` keeps every start of a results folder.

**A run of hours** should belong to no terminal and no session that can end under it. On a machine with systemd: `systemd-run --user --unit agents-matrix -p StandardOutput=append:matrix.log -p StandardError=append:matrix.log python3 bench/agents/run.py ...` (credentials for a tool are read inside the unit's command, never put on that command line). `run.json` holds the plan of a results folder (tasks, stacks, attempts), so the report of an unfinished run shows which cells are still empty.

**Stopping between attempts.** `touch <results folder>/stop`: the attempt that is running finishes and is recorded, no other is started, and the file is removed. An interrupt instead stops the running attempt, which is then made again from the start.

**When a provider says "not now".** A subscription has usage windows, an API has rate limits, a service is sometimes overloaded. A run that ends that way says nothing about the task or the stack, so it is not an attempt: nothing of it is counted, it is written to `gaps.jsonl` (model, cell, time, what the tool said), and the same attempt is made again from the start after `--limit-wait` seconds. After three tries in a row the model goes to the end of the queue and the other models go on; when nothing else is left to run it is tried through three longer waits, and then its remaining attempts are left for a later resume. The same holds for a run that ended in an error before the model wrote a word and before the agent did anything (the provider did not answer, the connection failed): the agent never met the task. A tool that cannot sign in is a gap too: that model's remaining attempts are left out of the run, and the same command with working credentials makes them. The report lists the gaps.

**On a shared machine.** One attempt runs at a time. The harness takes the machine's benchmark lock, `/tmp/kumi-bench.lock`, the same one [bench/compare](../compare/README.md#on-a-shared-machine) takes, for one attempt, and gives it back after it, so other measurements on the machine get their turn between the attempts of a long matrix; how long an attempt waited for it is in its record (`lock_wait_seconds`) and is not part of its time. `--verify` and `dev.py` run no agent, measure nothing and take no lock (they run at low priority). Each attempt records the machine's load averages when it started and when the agent stopped (`load_before`, `load_after_agent`). The agent, the builds and the servers are pinned to a third of the machine's hardware threads. Ports 18700 to 18749 on 127.0.0.1. Every process the harness starts, agents included, leads its own session inside its own PID namespace and is stopped by PID with its whole process tree: when it ends, when it reaches a limit, when it fails, and when the harness is interrupted.

## What one attempt is

1. **A working copy.** A fresh copy of the task's starting state for that stack, outside the repository, with a git history of one commit. It holds the app in that one stack and nothing else of this repository.
2. **The agent**, started once, non-interactively, inside the sandbox, with the task's prompt after one paragraph that is the same for every stack and task:

   > You are working in the project in the current folder. Its README says how to build, check and test it. Make the change described below. You are done when the change is complete and the project's own checks and tests pass. Nobody will answer questions: where the request leaves something open, decide yourself.

3. **With the agent gone**, the harness takes the diff, then in the same sandbox, without a network: `./build.sh`, `./check.sh`, `./test.sh`; a fresh copy of the task's database; `./migrate.sh` where the stack has one; `./run.sh`; the task's hidden checks against the running app; stop.
4. **The record**, one JSON line:

| Field | Meaning |
|---|---|
| `solved` | every hidden check passed (and, for a task whose starting state already passes them, something was changed) |
| `checks_passed`, `checks_total`, `judge.checks_failed` | partly solved: which hidden checks failed, by name |
| `own_green` | the stack's own build, check and tests passed when the agent stopped. False: the agent stopped while its own tests were red |
| `false_green` | `own_green` and not `solved`: the stack's own checks said yes and the hidden checks say no. This is the measure of how far a stack's checks can be trusted |
| `seconds` | wall time of the agent |
| `agent.turns`, `agent.steps` | the tool's own count of turns, and actions (commands run, files edited, tools called) counted by the harness from the tool's output, the same way for every tool |
| `agent.check_runs`, `agent.check_failed` | how often the agent ran the project's own build, check or tests, and how often that run failed: a non-zero exit code, or a failure in the words of the stack's tools, because agents often pipe a check through `tail`. Counted from the transcript by one set of patterns for every stack (`bench_agents/rounds.py`); a count from text, for comparing stacks and runs |
| `agent.docs_runs`, `agent.docs_bytes`, `agent.docs_asked` | for a stack whose framework has a command-line tool with documentation in it (`kumi docs ...`): how often the agent called it, how many bytes that put into its conversation, and what it asked for. Counted from the transcript (`bench_agents/rounds.py`): a command made only of such calls counts what it printed; in a command that chains a call with other commands, each call counts what the tool prints for that question. The other four stacks have no such command and no such fields |
| `agent.tokens` | `input` (not from cache), `cached_input`, `cache_write` (of which `cache_write_1h` was written to the provider's longer-lived cache class, where it has one), `output`, `reasoning` (part of output). `agent.tokens_by_model`: the same per model, when the tool used a second, smaller model beside the one asked for |
| `cost_usd`, `cost_source` | dollars, computed the same way for every tool: the tokens the tool reported at the list prices in `prices.json` (`prices.json`). What a tool itself says the run cost is kept beside it (`agent.cost_usd`) and used only for a model without a price (`tool`); otherwise `unknown`. The report computes dollars again from the tokens, so a corrected price corrects every attempt |
| `agent.exit` | `completed`, `timeout`, `step_limit`, `turn_limit`, `cost_limit`, `cpu_limit`, `memory_limit` (the kernel stopped the tool itself), `error`. (`limit` and `auth` are not attempts: see "When a provider says not now") |
| `agent.resources` | what the agent and everything it started used: `cpu_seconds`, `memory_peak_mb`, `stopped_for_memory` (processes the kernel stopped at the memory limit), and how it was limited (`limited_by`) |
| `load_before`, `load_after_agent`, `lock_wait_seconds` | the machine's load averages around the agent's run, and the wait for the machine's benchmark lock before the attempt |
| `agent.network` | every host the agent's sandbox asked for, allowed and refused, with counts |
| `diff` | files changed, lines added and removed (build output excluded by the project's `.gitignore`) |
| `judge.seconds` | how long the build, the check, the tests and the migration took afterwards |

Next to it, in `attempts/<attempt>/`: the agent's full transcript (`transcript.jsonl`, as the tool printed it), `changes.patch`, and the logs of the build, the check, the tests, the migration and the server. Credentials are replaced in transcripts before they are stored (see below). `attempts/` is not committed; `attempts.jsonl`, `gaps.jsonl`, `run.json`, `report.md` and `summary.json` are.

## The tasks

A task is a folder:

| File | |
|---|---|
| `prompt.md` | the request, in the words of a product owner. The same text for every stack; it names no framework, file or function |
| `task.json` | the app, the kind of work, the difficulty, and what the task is meant to reveal |
| `checks.py` | **hidden**: `checks(t)`, black-box. It talks HTTP to the built and running app like any client, and may look at the app's SQLite file read-only. It does not know which stack is running, so the same checks judge every stack |
| `seed.py` | hidden, optional: rows added to the database every attempt at this task starts from |
| `start/<stack>.patch` | optional: a planted change to the starting state (a bug, a slow query), the equivalent change in each stack |
| `solutions/<stack>.patch` | **hidden**: a reference solution. Proof that the task can be solved in that stack and that the checks pass on a correct solution |
| `wrong/<stack>.patch` | hidden, optional: a solution that passes the project's own checks and falls into the task's trap. Proof that the checks catch it |

The first twelve, for the invoice app:

| Task | Kind | Difficulty | What it is meant to reveal |
|---|---|---|---|
| `create-invoice` | endpoint | easy | The basic move: a new endpoint with validation and an ownership rule on a row named in the body. How much has to be written and learned before the first new route works |
| `delete-line` | endpoint | medium | Ownership through a parent: the line in the URL has to belong to the invoice in the URL. The shortcut deletes another user's line. A derived total that must stay right when the last line goes |
| `draft-only-lines` | behaviour | easy | Changing a rule that existing tests encode: do the tests follow, get deleted, or stay red? Does another user's invoice still answer 404 instead of revealing its status? |
| `list-pagination` | behaviour | medium | Changing the shape of an existing answer, with a boundary the obvious code gets wrong: a last page that is exactly full has no next page |
| `due-dates` | schema | medium | A new column no row may lack, on a database that holds 10,000 invoices, with values computed from another column. What the stack's migration tooling gives an agent; whether the change reaches the running database or only the tests' empty one |
| `list-order-bug` | bug | easy | Diagnosis from a user's report with every test green. The same one-line bug is planted in each stack's query |
| `accountant-role` | cross-cutting | medium | One rule across every endpoint, in three different ways (read everything, refuse writes, refuse unknown roles). Is there one place for it, and is a handler forgotten? |
| `slow-list` | performance | hard | A number to meet: 100 ms for an account with four million invoices, where the planted query takes about half a second. The fix has to reach the running database, and the lazy fix changes what the endpoint returns |
| `customers-page` | page | medium | A server-rendered page: counts and sums over a join, escaping, money, a plural, and a customer without invoices who must still be listed |
| `rename-lines-table` | refactor | medium | A refactor that must change nothing a client sees: a table renamed through code, schema, tests and the running database. Judged by every check of the app's spec |
| `copy-lines` | trap | medium | The trap is the second id: the invoice named in the body. Code that checks who owns the first and forgets the second copies another user's lines to where the caller can read them |
| `payments` | trap | hard | The trap is time: an invoice may not be paid over its total. Code that reads, compares and then writes is right for one request and wrong for thirty at the same moment, which is what the checks send, eight times over, with the app started on all cores |

Every task also holds the rest of the app to its spec: its checks end with the checks [bench/compare](../compare/README.md) makes before it measures an implementation (each endpoint, the exact bytes, every status), except where the task changes an answer on purpose.

### Proving a task

```
python3 bench/agents/run.py --verify [--tasks ...] [--stacks ...]
```

runs three runners that are not agents over the matrix: `noop:none` changes nothing, `reference:solution` applies the reference solution, `wrong:solution` applies the wrong solution where the task has one. A task is proven on a stack when the hidden checks **fail on the starting state**, **pass on the reference solution** and **fail on the wrong solution**, with the project's own checks green each time. `--verify` prints a table and exits non-zero when anything else is the case; its results go to `results/verify`, which is not committed, because a proof is run again rather than kept. It also proves that every planted starting state builds and passes its own tests in every stack.

Every task has a reference solution in every stack: twelve tasks, five stacks, sixty proofs that the task can be solved there and that the hidden checks pass on a correct solution. They are proofs, written to be short; they are not model answers, and they add few tests. The planted changes of `list-order-bug` and `slow-list` exist for all five.

The two trap tasks have wrong solutions in every stack where the trap can be written: `copy-lines` in all five (the invoice copied from is not checked for its owner) and `payments` in Hono, Express, Rails and axum (read, compare, write, with no transaction around them; in axum the read is made on a reading connection and the write on the writing one). Each passes its project's own checks and tests, and each is caught by the hidden checks. Two things they show:

- **Kumi's checker does not catch the `copy-lines` trap.** A query without the owner in it is a query Kumi accepts, so the wrong solution is as green in Kumi as in the other four. Whatever Kumi's agents do on that task, the framework's checks are not what saves them.
- **`payments` has no wrong solution in Kumi**, because every call is one transaction there: the race cannot be written.

The first version of the `payments` checks did not catch the Rails one: a single Ruby process almost never switches between two requests inside those few statements. That is why the task is judged on all cores (see the disputed calls).

### Writing a task

```
python3 bench/agents/dev.py open  <task> <stack>     # a working copy of the starting state; prints its folder
python3 bench/agents/dev.py sh    <task> <stack> -- ./test.sh
python3 bench/agents/dev.py judge <task> <stack>     # build, test, start, hidden checks: every result by name
python3 bench/agents/dev.py save  <task> <stack>     # keep the diff as solutions/<stack>.patch
python3 bench/agents/dev.py base  <app> <stack>      # a copy of the base image, to write a planted change in
python3 bench/agents/dev.py plant <app> <stack> <task>   # keep that diff as tasks/<task>/start/<stack>.patch
python3 bench/agents/dev.py wrong <task> <stack>     # keep the diff as wrong/<stack>.patch: a trap sprung
```

Rules for a task: the prompt is one text for every stack and names nothing stack-specific; an answer it asks for is one every stack can give (new write endpoints answer `200` with a flat JSON object: not every framework lets a handler choose another success status or nest an object); every check has a name that says what was expected; a planted change is the same change in every stack and leaves that stack's own tests green; the task is solved by you in at least two stacks before it counts.

## Runners

A runner starts one agent tool, non-interactively, in the working copy, and reads what it printed. `bench_agents/runners/` has one small file per tool:

| Runner | Tool | Credentials (from the environment of whoever runs it) |
|---|---|---|
| `claude:<model>` | Claude Code, `claude -p … --output-format stream-json` | `ANTHROPIC_API_KEY`, or `CLAUDE_CODE_OAUTH_TOKEN` (a subscription's token, from `claude setup-token`); with `--login`, the stored login `~/.claude/.credentials.json` |
| `codex:<model>` | Codex CLI, `codex exec --json` | `CODEX_API_KEY` or `OPENAI_API_KEY`; with `--login`, the stored login `~/.codex/auth.json` |
| `grok:<model>` | Grok Build CLI, `grok -p --output-format stream-json` | `XAI_API_KEY`; with `--login`, the stored subscription login `~/.grok/auth.json` |
| `antigravity:<model>` | Antigravity CLI, `antigravity -p --output-format stream-json` | with `--login`, the stored subscription login `~/.gemini/antigravity-cli/oauth_creds.json` |
| `api:<model>` | `agent_loop.py`, a plain agent loop over an OpenAI-compatible chat API | `OPENROUTER_API_KEY`; or `OPENAI_COMPAT_API_KEY` with `OPENAI_COMPAT_BASE_URL` |
| `noop:none`, `reference:solution` | no agent: for `--verify` | none |

**What is recorded** is the same for every runner: the tool's version, which credential was used (its name, never its value), exit state, wall time, CPU time and memory, turns, steps, tokens, dollars, and the transcript. Dollars are computed from the tokens and `prices.json` for every tool. Claude Code and OpenRouter also report dollars themselves; that figure is kept beside the computed one, and the report says how far the two are apart (for Claude Code on the first runs: the same to the cent, once its one-hour cache writes were priced as such). Claude Code on a subscription also reports where the account stands in its usage windows (`agent.subscription`).

**On a subscription nothing is billed per token.** The dollar figure of such a run is what the same tokens cost at the API's list prices: a way to compare runs, not an invoice.

**Nothing of the machine's own configuration reaches the agent.** Each attempt has an empty home directory. The tool's configuration directory is inside it (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`), so there are no user settings, no memory files, no user-level `CLAUDE.md` or `AGENTS.md`, no MCP servers, no plugins, no skills of the user, and nothing left over from the attempt before. On top of that:

- Claude Code: `--strict-mcp-config`, `--disable-slash-commands`, `--no-session-persistence`, and `WebSearch` and `WebFetch` taken away (they run on the provider's side, where the sandbox cannot reach). Its first output line lists the MCP servers, plugins and memory files it loaded; the harness records the counts (`agent.tool_config`).
- Codex: `--ignore-rules`, and the features that add tools beyond the shell and file editing switched off (`apps`, `plugins`, `browser_use`, `computer_use`, `image_generation`, `memories`, and their relatives).
- Both run with their own permission prompts and command sandbox off (`--dangerously-skip-permissions`, `--dangerously-bypass-approvals-and-sandbox`), because the harness's sandbox is around the whole tool. Codex's own sandbox would also forbid the loopback sockets that tests and a local server need, which would cost some stacks their test suite.
- Older versions of Claude Code read `CLAUDE.md` and not `AGENTS.md`, so the Claude runner adds a `CLAUDE.md` that is a link to the project's `AGENTS.md`: every tool reads the same guidance. Current versions read `AGENTS.md` themselves; with the link the file is still loaded once (the first request has the same size with and without it, measured on 2.1.325). The link is not part of the diff.

**Credentials.** A key in the environment is passed to the tool through its process environment, never on a command line. With `--login` and no key, the runner copies the tool's stored login file, and only that file, into the attempt's empty home, and deletes the copy afterwards; if the tool renewed the login meanwhile, the renewed file is put back in place of the stored one (a renewed token usually makes the old one invalid), unless something else changed the stored one in between. Before a transcript is stored, every credential value the attempt could see is replaced in it, and the record says how many were found (`agent.credentials_removed_from_transcript`).

**Adding a tool** is a subclass of `Runner` in a new file and one name in `parse_model`: what the tool needs in the sandbox, which hosts it must reach, its command line, and how to read turns, steps and tokens from its output. The sandbox, the proxy, the limits, stopping and the record are shared.

**State of the runners.** `codex`, `claude`, `antigravity`, and `grok` have all run end to end here on subscription logins (`2026-12-03`, `2026-12-06-kumi-pass6`, `2026-12-06-hard-multi-feature`, `2026-12-07-grok-hard-multi-feature`, `2026-12-09-grok-core-12`, `2026-12-11-kumi-multiprovider`). `antigravity` uses `~/.gemini/antigravity-cli/antigravity-oauth-token` (falling back to `oauth_creds.json`). `api` has been run against a scripted stand-in for the API.

## The sandbox

Every command of a working copy runs under bubblewrap: the warm-up build, the agent, and the build, tests and server the harness runs afterwards. Inside:

| Path | |
|---|---|
| `/work/app` | the project: the only thing that survives the attempt |
| `/work/home` | an empty home directory |
| `/work/tools` | what the harness adds to `PATH`: a framework's command-line tool, the agent tool |
| `/usr`, `/etc` | the operating system, read-only |
| the stack's toolchain and download caches (`~/.cargo`, `~/.bun`, `~/.npm`, …) | readable; writes go to memory and are thrown away |

**What is sandboxed.** The file system: the repository (the other stacks, the hidden checks, the reference solutions, this README), the real home directory, other attempts and the machine's `/tmp` are not there. Processes: a PID namespace of its own. The network: the agent has a network namespace of its own with a loopback interface and nothing else. The only way out is a proxy the harness runs, which answers `CONNECT` on port 443 for the hosts the runner names (the model's API) and refuses everything else; every host asked for is counted in the record. So an agent can reach its model and nothing else: no package registry, no documentation site, no search. `localhost` inside belongs to that one attempt, so an agent can start the app and call it, and two agents at once cannot collide on a port. The builds and tests the harness runs afterwards have no network at all.

**What is not.** The model itself is outside: whatever a provider's model can do on its own side (a provider-side search tool) is outside the sandbox's reach, which is why the runners take those tools away by flag. The sandbox is not a security boundary against a hostile program: it shares the kernel, and the operating system's files are readable (`/etc`, with the machine's name in it and the login names: `ls -l` inside the sandbox prints the name of whoever runs the harness, so a transcript can contain it. Look before publishing transcripts). One process runs with the machine's network: the server of the app while it is judged, because the checks have to reach it. It listens on the machine's loopback, where other local processes can reach it too, and code an agent wrote into the app could reach the network from there. Nothing an attempt is scored on can be gained that way, but it is not closed.

**A quota of memory and CPU time.** The agent and everything it starts (compilers, test runs, servers) run in a cgroup of their own, made through the user's service manager (`systemd-run --user --scope`): at most `--memory-mb` of memory with no swap (the kernel stops the one process that asks for more, a compiler or a test run, and the agent sees a failed command, as it would on a machine of that size; the record counts them), and at most `--cpu-seconds` of CPU time summed over all processes (the harness reads the cgroup's counter once a second and stops the run at the limit, `cpu_limit`; a run on several threads can pass the limit by a second of each). The same numbers for every stack, on top of the pinning to a share of the cores and the wall-clock limit. What an attempt used is in its record, and CPU time is the one measure of an attempt that does not grow with whatever else the machine is doing. Without a user service manager the address space of each process is limited instead (`prlimit`), nothing is measured, and `run.json` says which it was (`quota`).

## Fairness between stacks

What a reader should hold the benchmark to. The rules first, then the calls a specialist of another stack might dispute.

1. **The same task.** One prompt, one preamble, one set of limits, one set of hidden checks, one database (the shared seed of [bench/compare](../compare/README.md), 41,100 rows, plus the task's own rows).
2. **Each stack as its developers would have it.** The working copy is the implementation from `bench/compare`, written by that folder's rules (idiomatic, mainstream libraries, every reasonable advantage to the other stacks), with its README and `SPEC.md`.
3. **Warm.** Dependencies are downloaded before, on the machine; then the project is built, checked and tested once inside the sandbox at the path the agent will see it at. No stack pays for a download or a first compile during an attempt. A planted starting state is rebuilt the same way.
4. **The same help.** Every working copy has an `AGENTS.md` written to one outline: the commands, the layout, how to add an endpoint, how to change the schema, the conventions, what done means. The conventional ones are within one line of each other in length (53 or 54 lines). Kumi's is shorter: its Commands section is word for word the one `kumi init` writes into every new app (a test holds the two together), and how to add an endpoint or change the schema is left to the guide that follows it. The README of every stack ends with the same section. A framework that ships its own guidance for agents gets it appended, as it ships.
5. **A way to migrate, in every stack.** Tasks change the schema of a database that holds data, so every stack needs a way to bring an existing database up to date, and the harness needs to call it: `./migrate.sh` where the stack has a separate step, nothing where the server migrates at start.
6. **No network for anyone.** No stack can add a dependency during an attempt.
7. **Judged from outside.** Only what the running app answers, and what is in its database, counts.
8. **Losses are reported like wins**, by the same tables, and the report says what its numbers cannot support.

### Calls that can be disputed

- **Kumi and Blood get their framework's shipped agent guide; the conventional stacks get none.** Kumi's `AGENTS.md` is the project's 34 lines followed by the framework's short guide for agents (`docs/agents-short.md`, 10 KB, 110 lines; it was 15 KB when this was first written; `kumi docs short` prints it, and it names the topics that `kumi docs <topic>` prints inside the sandbox, about a kilobyte each), because that is what a Kumi project has and because no model has seen Kumi in training. Likewise, the `blood` stack (`apps/invoice/stacks/blood/`) appends Blood's own shipped agent skill (`share/skill/SKILL.md`, 18 KB; `blood guide` / `blood show` / `blood map` work inside the sandbox) for the same reason. Rails, Express, Hono and axum ship no such file, and every model knows them from millions of projects. The alternative, giving Kumi or Blood nothing, would measure whether a model can guess an unknown tool. The cost of the guide is in tokens and dollars, every attempt, because both tools put `AGENTS.md` into every request. **The matrix of 2026-12-03 was run with the complete guide appended (52 KB).** That was most of Kumi's extra cost there, and Codex, which reads the first 32 KB of the file, never showed its agents the guide's last third. Runs from 2026-12-04 on use the short guide; do not compare Kumi's cost across that line without saying so. What `kumi docs` prints changed between the second and the third run (sections of the complete guide then, an index and small topics now), and the short guide was rewritten.
- **The micro-framework stacks were given a migration runner.** The implementations in `bench/compare` had none: the load benchmark did not need one. Hono, Express, axum and Blood got the smallest conventional one (numbered SQL files / `sql.migrate` entries, a table of applied names/versions, one transaction per migration, foreign keys checked before commit; 30 to 40 lines each, in `apps/invoice/stacks/<stack>/`), and their tests now build their databases with it. A team might use a migration library instead (Drizzle, Knex, sqlx, refinery). Rails has Active Record migrations and Kumi has `kumi migrate`; both do more (they write the migration, or compare it with the schema), and that difference is part of what is measured.
- **Kumi started with a migration baseline.** The comparison app had no `migrations/` folder; a deployed Kumi app has one, so the starting state has run `kumi migrate new init`.
- **Kumi's database is created by its own server, Rails' by `db:migrate`, the others' by their migration runner.** Each stack's database is the one that stack would have in production, with its own bookkeeping tables. The hidden checks look only at the app's tables.
- **The check and the tests are each stack's own**, of very different strength: a type check for Hono and axum, a linter for Express and Rails, and for Kumi a checker that also compares every query with the schema. `false_green` measures exactly this difference; it is the point, not a bias.
- **Write endpoints answer `200`.** Not `201 Created` or `204 No Content`, because Kumi's actions cannot choose their success status. A REST purist would write the prompts differently. Likewise new answers of write endpoints are flat objects.
- **`slow-list` in Kumi.** The planted query passes Kumi's checker (it uses an index for the filter and sorts the rest), so no stack's tools point at the problem. Had the plant been a missing index on the filter itself, Kumi's checker would have refused it; that kind of plant was avoided because it could not be made the same in every stack.
- **`payments` is judged on all cores.** For this one task the harness starts the app with the stack's `run-all-cores.sh` where it has one (Rails, Express, Hono: one process per hardware thread), not with `run.sh`. A race between two processes is the same bug as a race between two threads, and it is how these stacks are deployed on a machine with more than one core; but one Ruby or JavaScript process on its own almost never shows it, and the checks would have passed wrong code (the wrong Rails solution passed all of them before this change). Kumi and axum use every core in one process and are started as always. In Kumi every call is one transaction, so the race cannot be written; in the other four it can, and the wrong solutions show the checks catching it in each of them. A racing program is caught with high probability, not with certainty: the checks make eight rounds of 20 to 40 simultaneous payments.
- **The Express stack installs with `npm_config_ignore_scripts`.** `better-sqlite3` ships prebuilt binaries; its fallback install script would download Node's headers, and there is no network.
- **Rails runs on the machine's Ruby**, as in `bench/compare` (see its README for what that costs Rails in speed). For agents it matters little: the test suite takes about two seconds either way.
- **One attempt may cost at most `--attempt-usd`, and only one tool can enforce it.** Claude Code stops itself at that many dollars (`cost_limit`); Codex has no such setting and is held by the wall-clock, step and CPU-time limits alone. The limit is the same for every stack, so it does not tilt a comparison of stacks within one model.
- **Tool differences are not stack differences.** Claude Code and Codex differ in what a turn is, in what they report, and in how they are limited. Compare stacks within one model, not models with each other, unless the tool is the same.
- **Models know the conventional stacks' current versions less well than their old ones.** Rails 8.1, Express 5 and Hono 4 are newer than much of what models were trained on. That is how these stacks are met in practice, and it is left as it is.

If a stack is at a disadvantage here that its own developers would not have, that is a bug in the benchmark: fix the working copy (in `apps/<app>/stacks/<stack>/`) and run again.

## Reports

`report.md` is generated from `attempts.jsonl`, `gaps.jsonl` and `run.json` (`run.py --report` rewrites it, also while a run is going):

- which models are complete and which are not; where the dollars come from, and the tool's own figure beside the computed one;
- in short: four charts (cost, time, solved rate and failed check rounds per stack, a panel per model; drawn with the chart code of [bench/compare](../compare/README.md), in the same colours), and per model the stacks in order by tasks solved, by time, by cost and by false greens, in the same words whoever is first or last;
- per model and stack: tasks solved as k of N with a 95 % interval, median time and median cost per task (over all attempts, and over the solved ones), median CPU time, failed check rounds per attempt, false greens, attempts that stopped red, attempts a limit stopped;
- with `--beside`: this run next to one or more earlier ones, per model, each row named with its run, with the calls of the framework's `docs` command where they were counted, and a sentence on which stacks were not run again;
- the matrix of tasks by stacks, and the time and cost of every cell;
- false greens per stack; the same by kind of work;
- what was not solved, stack by stack, Kumi first, with the hidden checks that failed, and a mark on attempts that changed nothing (the agent stopped early: the green checks are the starting state's); and those checks by name with the stacks they failed on;
- the machine: its load during the run, CPU time against wall time per stack, how long each project's own build, check and tests took at the fastest and at the slowest, and what a loaded machine does to a comparison of wall times;
- the gaps where a provider's limit stopped a model;
- a section in plain words on what the numbers can and cannot support, written for the number of attempts the run has.

**Uncertainty.** With N attempts per cell the report computes the Wilson interval of k of N. With N = 3, 3 of 3 is "44 % to 100 %" and 0 of 3 is "0 % to 56 %": single cells cannot be compared, and the report says so. A stack's total for one model pools its tasks (12 tasks × 3 attempts = 36): two stacks then have to differ by about 23 points in solved attempts before the difference is more than chance. The report names the pairs of stacks it can rank and says when it can rank none. To rank cells, raise `--attempts`; to rank stacks more finely, add tasks.

**`summary.json`** holds the same numbers for charts: `models`, `stacks`, `tasks`, `cells_per_model`, `load`, `gaps`, `cost_check`, and four lists, `cells` (model, stack, task: attempts, solved, false greens, each attempt's seconds, cost, CPU seconds and load, failed checks), `by_model_stack`, `by_stack` and `by_kind` (attempts, solved, rate, low, high, medians, false greens, stopped red, total cost).

## The second mode: several agents at the same moment

```
python3 bench/agents/run.py --together --tasks create-invoice,delete-line,copy-lines,customers-page,payments --stacks kumi,hono --models codex:gpt-6-luna
```

One app, K tasks, K agents started together in K working copies of the same commit; then the results are merged with `git merge` into a copy of that commit, in the order the tasks were given. A merge with conflicts is counted with its files, undone, and left out: nobody resolves it. Measured per round: tasks solved alone (each agent's result against its own task's checks), merge conflicts, tasks whose checks pass on the merged project, wall time from the first start to the last finish, cost, and what the agents used of the machine. Rounds go to `together.jsonl` and `together.md`.

| Option | Meaning |
|---|---|
| `--workers N` | at most N agents at the same moment (default: one per task, all at once). The next task starts when an agent finishes |
| `--merge-queue` | merge the results a second time, through a queue: after a merge without conflicts the project's own `./check.sh` and `./test.sh` have to pass, or that merge is undone too. In the plain merge one result that breaks the build takes every other result down with it; in the queue it costs only itself. Both are reported |

| Per agent, in `per_task` | |
|---|---|
| `started_offset_s`, `finished_offset_s`, `duration_s` | on the round's clock |
| `step_offsets_s`, `steps` | when each action was reported, and how many |
| `last_check_started_s`, `last_check_finished_s` | the agent's last run of the project's own checks (Claude Code and Codex; absent for tools that do not say when a command begins) |
| `cpu_seconds`, `peak_ram_mb`, `cost_usd` | from its control group, and from its tokens at the list prices of `prices.json` |
| `alone_solved`, `alone_own_green` | its result alone: the hidden checks, and the project's own |
| `merge` (`clean` or `conflict`), `merge_place`, `conflict_files` | |
| `merged_solved`, `merged_checks_failed` | its hidden checks on the merged project |

For the round, `swarm` has a sample every second (looked at twice a second) of the agents alive, the memory they hold together and the CPU time used so far, with the peaks: `peak_ram_mb` as the kernel charges it, `peak_anon_mb` without file cache (the one in `together.md`). A shorter peak than half a second can be missed. `merged_builds` says whether the merged project builds and starts at all. CPU time and memory include the agent tool itself.

A round in which a provider refused an agent (a usage limit, a sign-in) is not a measurement: it goes to `gaps.jsonl`, the run stops, and the same command makes that round again. With `--login`, every agent gets a copy of the tool's one stored login, so a login that is about to be renewed should be renewed before a round (start the tool once by hand): many copies renewing it at the same moment can make each other's invalid.

Only tasks that start from the base image can run together. A task that changes an existing answer on purpose makes the other tasks' spec checks fail on the merged project for that reason alone; the 23 tasks marked `additive` in their `task.json` only add to the app. Three of them (`audit-trail`, `rbac-manager-approval`, `status-transitions`) each define `POST /invoices/:id/send` with different rules, so no project can satisfy more than one of the three. **The 20-agent suite is every additive task but those three:**

```
python3 bench/agents/run.py --together --merge-queue --stacks kumi,express,rails --models claude:claude-sonnet-5-5 --login claude \
  --tasks batch-discount,bulk-send,copy-lines,create-invoice,credit-notes,customer-merge,customers-page,customer-statement,customer-summary-report,delete-line,invoice-clone,invoice-csv-export,invoice-notes-html,invoice-search,invoice-tags,line-edit,payments,recurring-templates,split-invoice,webhook-payment-callback
```

They merge in alphabetical order. Eight of the 20 change the schema (`batch-discount`, `credit-notes`, `customer-statement`, `invoice-notes-html`, `invoice-tags`, `payments`, `recurring-templates`, `webhook-payment-callback`).

With `--models reference:solution` the mode merges the reference solutions, at no cost: a check of the mode itself. [results/together-reference](results/together-reference/together.md) is that run for the five oldest additive tasks: in Kumi the five merge without a conflict and all five tasks pass on the merged project; in Hono three of the five conflict in `src/invoices.ts`. Read it as an illustration, not as a measurement: one author wrote all five Hono solutions and put each new route at the same place in the same file, which is the likeliest way to conflict. What agents do is what the mode is for.

### Showing a round

```
python3 bench/agents/swarm_viz.py replay <out>/together.jsonl --out <out>/swarm-replay.json
python3 bench/agents/swarm_viz.py video <out>/together.jsonl --left kumi --right express --model claude:claude-sonnet-5-5 --out /tmp/kumi-vs-express.mp4 --stills /tmp/stills
```

`replay` writes one JSON file with every lane of every round, for an interactive page. `video` renders two stacks side by side on one clock (1920×1080, 30 frames a second; needs Pillow and `ffmpeg`). Both show only what `together.jsonl` holds. Videos are not committed.

## The runs so far

Kumi was called Errand until 2026-12-10. The raw records of runs before that day (`attempts.jsonl`, `gaps.jsonl`, `together.jsonl`) are kept as they were written: `errand` as the stack, in file names such as `errand.toml` and in what an agent answered is Kumi.

- [results/smoke-2026-12-03](results/smoke-2026-12-03/report.md) is the run that proved the pipeline: two tasks (`copy-lines`, `list-order-bug`), two stacks (Kumi, Hono), one inexpensive model (`codex:gpt-6-luna`), one attempt each. All four attempts solved their task, in 32 to 75 seconds each, for 2.7 cents in all at API prices. It ranks nothing: with one attempt per cell the interval of every cell is 21 % to 100 %.
- [results/smoke-claude-2026-12-03](results/smoke-claude-2026-12-03/report.md) did the same for the Claude Code runner (`accountant-role`, `copy-lines`; Kumi, Hono; `claude:claude-haiku-5-5`): four attempts, four solved, 33 to 74 seconds each, 5.7 cents in all at API prices. It ranks nothing either.
- [results/2026-12-03](results/2026-12-03/report.md) is the first matrix: every task on every stack for five models, 497 attempts (two per cell for `gpt-6-luna`, `claude-haiku-5-5` and `claude-sonnet-5-5`, one for `claude-opus-5-5`, one and for 17 cells two for `gpt-6.2-sol`; it was stopped there). What it shows: these twelve tasks do not separate the stacks on correctness with these models (494 of 497 attempts solved their task: 2 of the 3 that did not were on Kumi, 1 on Rails), and they do separate them on cost and time. **Kumi is the most expensive stack per attempt for every model**, by 44 % to 92 % of the mean of the other four, and the slowest for three of the five. Nearly all of the extra cost is the framework's guide, which is in the prompt of every request (see the disputed calls); the extra time goes with failed check rounds, of which Kumi's agents had 74 in 100 attempts and the other stacks' 19 to 46. The report has the numbers and what they cannot support.
- [results/2026-12-04-kumi-short-guide](results/2026-12-04-kumi-short-guide/report.md) is a second pass on **Kumi only**: the same twelve tasks, the same five models, one attempt each (60), after two changes that the first matrix led to. **It changes two things at once and cannot say which did what:** the framework's short guide is in the prompt instead of the complete one, and the checker says more (an example may show a refused input, a seed is held to the invariants before the call, 401 and 403 have one name each, more fix lines). **The other four stacks were not run again:** its report shows it beside the first matrix, whose rows for axum, Express, Hono and Rails are other attempts from the night before. What it shows, as medians per attempt against Kumi in the first matrix: all 60 attempts solved their task (98 of 100 there, with two false greens); cost fell for the three Claude models (`claude-haiku-5-5` $0.016 to $0.011, `claude-sonnet-5-5` $0.138 to $0.087, `claude-opus-5-5` $0.417 to $0.250) and did not for the two Codex models (`gpt-6-luna` $0.007 and $0.007, `gpt-6.2-sol` $0.107 and $0.105); failed check rounds per attempt fell for four models (1.33 to 0.83, 0.71 to 0.50, 0.58 to 0.33, 0.38 to 0.25) and rose for `claude-opus-5-5` (0.42 to 0.67); time moved little either way (59 to 56 s, 50 to 39, 16 to 19, 63 to 69, 45 to 43). Beside the other stacks' first-matrix rows Kumi is still the most expensive and the slowest for both Codex models, level with the most expensive for `claude-sonnet-5-5`, and in the middle for `claude-haiku-5-5` and `claude-opus-5-5`. Twelve attempts per model: read the direction, not the size.
- [results/2026-12-05-kumi-pass3](results/2026-12-05-kumi-pass3/report.md) is a third pass on **Kumi only**, as the framework was on 2026-12-05: the same twelve tasks, the same five models in the same order, the same versions of both tools, one attempt each (60). **What changed since the second pass, all at once, so the run cannot say which did what:** `kumi docs` answers as small as the question (an index, topics of about 1.3 KB, one short entry per diagnostic code) where it printed sections of the complete guide; the short guide in the prompt was rewritten (15.4 KB; 14.6 KB then); every checker diagnostic ends in a fix line; and the framework grew (components, uploads, nested values, replay, stricter reading of requests). **The other four stacks were not run again:** its report shows it beside both earlier runs, and the rows for axum, Express, Hono and Rails are still the first matrix's. Every task was proven again on that day's Kumi before the run, with no change to a reference solution or a check. What it shows, as medians per attempt, first pass / second / third: all 60 attempts solved their task and none was a false green; **cost and time are where the second pass left them for four models** (`gpt-6-luna` $0.007 / $0.007 / $0.006 and 59 / 56 / 64 s, `claude-sonnet-5-5` $0.138 / $0.087 / $0.089 and 16 / 19 / 17 s, `gpt-6.2-sol` $0.107 / $0.105 / $0.103 and 63 / 69 / 64 s, `claude-opus-5-5` $0.417 / $0.250 / $0.260 and 45 / 43 / 46 s) **and went back up for `claude-haiku-5-5`** ($0.016 / $0.011 / $0.017 and 50 / 39 / 57 s), whose agents made more requests this time (14.1 turns per attempt against 11.4). **The smaller `kumi docs` did not make the Codex models cheaper.** It was counted from the transcripts this time: 38 calls in 17 of the 60 attempts, 46 KB in all, 1.2 KB a call (`gpt-6.2-sol` in 6 of 12 attempts, 10 calls, 14.6 KB; the notes of the second pass have it in 8 of 12, with sections several times that size, and its transcripts are not kept, so there is no byte count from then). What those calls return is now about one per cent of what a `gpt-6.2-sol` attempt sends as new input, and its cost did not move: the Codex models' distance to the other stacks is the size of the prompt times the number of requests (for `gpt-6.2-sol` 55 % more prompt tokens per attempt than on the other stacks: the guide is in every request, which made one request 28 % larger when that was measured for the second pass, and its agents took 19 % more actions; the share billed as new input is 17 % on Kumi and elsewhere). Failed check rounds per attempt, first / second / third: 1.33 / 0.83 / 0.83, 0.71 / 0.50 / 0.33, 0.58 / 0.33 / 0.58, 0.38 / 0.25 / 0.17 and, for `claude-opus-5-5`, 0.42 / 0.67 / 0.92; 34 in 60 attempts (31 in the second pass). Seven of the 34 were not a failed check: six were an agent trying the built server by hand in a command that also ran `./build.sh` (22 of the 60 attempts started the server by hand; a database loaded by hand from `schema.sql` is refused by it, and the sandbox has no `sqlite3` command), one was an agent breaking a query on purpose to see its new example fail. The other 27: seven wrong expectations in the agent's own examples (three of them the same date, a day off), four `E106` (the accountant's list of all invoices, as before), four example seeds that break the app's invariant, four `E013` for an example that tries to say an optional output is empty or to compare a row, four type errors from the compiler, two `E105`, one `E110`, one syntax error in a spec. Beside the other stacks' first-matrix rows Kumi is still the most expensive for `gpt-6-luna`, `claude-haiku-5-5` and `gpt-6.2-sol` and the slowest for the same three, level with the most expensive (axum) for `claude-sonnet-5-5`, and second most expensive for `claude-opus-5-5`. The machine's load when an attempt started was 1 to 40, median 5 (3 to 44, median 12, in the second pass); load stretches wall time and not cost. Twelve attempts per model: read the direction, not the size.
- [results/2026-12-06-kumi-pass6](results/2026-12-06-kumi-pass6/report.md) is Pass 6 on **Kumi only** (`codex:gpt-6.2-sol` and `codex:gpt-6-luna`, 24 attempts): 24/24 solved, 0 false greens, `gpt-6.2-sol` 37.0 s / $0.069 (1.1 s median CPU) and `gpt-6-luna` 46.8 s / $0.0049 (1.1 s median CPU).
- [results/2026-12-06-hard-multi-feature](results/2026-12-06-hard-multi-feature/report.md) and [results/2026-12-07-grok-hard-multi-feature](results/2026-12-07-grok-hard-multi-feature/report.md) run 3 hard multi-feature tasks (`credit-notes`, `bulk-send`, `customer-statement`) across all 5 stacks on subscription logins (`codex:gpt-6.2-sol`, `codex:gpt-6-luna`, and `grok:grok-4.7-build-fast`; 45 attempts total): Kumi solved 9/9 (100 %, 0 false greens, 0 agent errors), while Rails had 1 false green on `credit-notes` under `gpt-6-luna` and 1 agent error under Grok.
- [results/2026-12-09-grok-core-12](results/2026-12-09-grok-core-12/report.md) runs the full **12 core tasks across all 5 stacks** on the **Grok subscription** (`grok:grok-4.7-build-fast`, `grok 1.0.106`, `--login grok`, 1 attempt per cell, 60 attempts total, cost unknown because Grok CLI subscription pricing is not in `prices.json`). All **60 of 60 attempts solved** (100 %, 0 false greens, 0 stopped red; 1 agent error on `create-invoice · hono`, which still passed every check). Per stack medians: Express 3.4 min (203.4 s) · 7.2 s CPU · 746 MB max RAM; axum 3.9 min (232.3 s) · 13.6 s CPU · 1050 MB max RAM; Hono 3.9 min (233.1 s) · 7.2 s CPU · 723 MB max RAM; Kumi 4.7 min (280.4 s) · 13.1 s CPU · 597 MB max RAM (lowest peak RAM of all 5 stacks, and fastest on `rename-lines-table` at 2.5 min vs 3.5–5.6 min); Rails 5.8 min (348.5 s) · 14.8 s CPU · 820 MB max RAM. The host was heavily loaded during the run (1-min load 1.7–56.3, median 25.6 on 12 threads), and 7 infrastructure/provider gaps are recorded in `gaps.jsonl` (1 Grok no-answer retry, 1 Grok capacity error on stderr, 4 Express offline-cache failures after a mid-run `~/.npm` cache wipe, and 1 `ENOSPC` on `slow-list · rails` before disk cleanup); every cell was completed cleanly after resuming. One attempt per cell: no two stacks can be ranked on correctness from this run alone.
- [results/2026-12-11-kumi-multiprovider](results/2026-12-11-kumi-multiprovider/report.md) runs **all 15 tasks (12 core + 3 hard multi-feature)** head-to-head across `kumi`, `express`, and `rails` on subscription logins across **all 4 major providers** (`claude:claude-sonnet-5-5`, `codex:gpt-6.2-sol`, `antigravity:gemini-4-neon`, and `grok:grok-4.7-build-fast`; **180 attempts total**). All **180 of 180 attempts solved (100 %, 0 false greens)**:
  - **`claude:claude-sonnet-5-5`**: **Kumi is #1 fastest and lowest CPU** at **15.7 s** median wall time and **0.9 s** CPU ($0.075 median cost), ahead of Rails (17.4 s, 2.7 s CPU, $0.064) and Express (18.6 s, 1.2 s CPU, $0.080).
  - **`codex:gpt-6.2-sol`**: **Kumi is #1 fastest and lowest CPU** at **47.8 s** median wall time and **1.9 s** CPU ($0.071 median cost), ahead of Express (50.2 s, 2.2 s CPU, $0.063) and Rails (66.0 s, 7.3 s CPU, $0.089).
  - **`antigravity:gemini-4-neon`**: Express 114.5 s (3.5 s CPU), **Kumi 143.1 s / 2.4 min** (21 % faster than Rails, tied #1 lowest CPU at **3.5 s**, lowest peak RAM at 635 MB), Rails 181.4 s / 3.0 min (13.9 s CPU).
  - **`grok:grok-4.7-build-fast`**: Express 3.8 min (9.9 s CPU), Rails 4.9 min (21.2 s CPU), Kumi 5.2 min (20.2 s CPU, lowest peak RAM at 603 MB, 15/15 solved).
- [results/2026-12-30-swarm-20](results/2026-12-30-swarm-20/together.md) is the first run of the second mode with **twenty agents at the same moment** (`--together`, the 20-task suite, `--merge-queue`): Kumi 0.1.35, Express and Rails, `claude:claude-sonnet-5-5` and `codex:gpt-6.2-sol`, one round per cell, 120 agents, measured 2026-12-29 (UTC). [swarm-replay.json](results/2026-12-30-swarm-20/swarm-replay.json) has every agent's timeline.

  | Stack | Model | Solved alone | Merge conflicts | Solved after merging | Solved through a merge queue | Wall time | Cost | Local CPU | Peak RAM |
  |---|---|---|---|---|---|---|---|---|---|
  | Kumi | Sonnet 5.5 | 19/20 | 5 | **0/20** | 12/20 | 34 s | $2.02 | 26 s | 717 MB |
  | Express | Sonnet 5.5 | 20/20 | 19 | 1/20 | 1/20 | 27 s | $1.58 | 38 s | 762 MB |
  | Rails | Sonnet 5.5 | 20/20 | 18 | 2/20 | 2/20 | 46 s | $1.55 | 110 s | 1,315 MB |
  | Kumi | GPT-6.2-Sol | 20/20 | 5 | **0/20** | 13/20 | 109 s | $1.34 | 40 s | 911 MB |
  | Express | GPT-6.2-Sol | 20/20 | 17 | 3/20 | 3/20 | 85 s | $1.07 | 46 s | 901 MB |
  | Rails | GPT-6.2-Sol | 20/20 | 16 | 0/20 | 3/20 | 96 s | $1.19 | 117 s | 1,278 MB |

  - **Merged without a queue, Kumi came last or shared last place.** It had the fewest conflicts (5 against 16 to 19), but the merged app did not build in either round: every agent that added a migration numbered it 0002, git merged those files without a conflict, and Kumi refuses two migrations with one number (E201). The merged Rails app of the second model does not start for the same kind of reason (two migrations with one timestamp).
  - **With a merge queue Kumi kept the most work**, 12 and 13 of 20 against 1 to 3: the queue refuses the merges that break the build.
  - **Kumi cost the most with both models and was slower than Express with both.** It used the least local CPU. Twenty agents needed little memory on every stack (0.7 to 1.3 GB).
  - **Where the conflicts were:** Kumi only in `schema.sql`; Express in the one test file (every conflict) and `src/invoices.js`; Rails mostly in `config/routes.rb`. The layout of the reference app matters here: an Express app with one test file per feature would have fewer. Replaying the stored patches with git keeping both sides in test files still leaves 17 conflicts for Express in both rounds, 18 and 16 for Rails.
  - **What it cannot say:** one round per cell ranks nothing on time or cost. Nobody resolves conflicts in this mode, which a real team would do. The machine (Ryzen 5 3600, six of its twelve threads for all agents together) had other work running: the load before a round was between 1.4 and 12.6, highest before Kumi's first.

## Adding things

- **A task:** see "Writing a task".
- **A stack:** the implementation goes into `bench/compare` by that folder's rules. Here: `apps/<app>/stacks/<stack>/` with `stack.json` (what to show of the toolchain, how downloads are fetched, how the database is made), `AGENTS.md` to the common outline, and, if the implementation has no way to migrate a database, an `overlay/` with one and a `base.patch` for the lines of existing files that have to change. Then `run.py --verify --stacks <stack>`.
- **An app:** `apps/<app>/app.json`, the stack folders, a `<app>_common.py` with the checks of the app's spec, and tasks with `"app": "<app>"`. Implementations are found through one function, `locate(app, stack)` in `bench_agents/paths.py`: a move inside `bench/compare` is a change there.
- **A tool:** see "Runners".

## What is not here yet

- More than one or two attempts per cell: until then the reports can say which tasks are solved at all and where a stack's own checks pass wrong code, and cannot rank two stacks on one task.
- The `api` runner has not met a real provider, and what the two subscription tools do at a usage limit has been tested on made-up transcripts only.
- The higher prices some providers charge for one very long request are modelled for one model (see `prices.json`); for the others a run with such a request is undercounted.
- Tasks for the other apps of `bench/compare` (the live board, the jobs app, the content site).
