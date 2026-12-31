# Agents on the same tasks, stack by stack

**Kumi v0.1.35 (Rust 1.101.0): impact/graph/--affected, 112x smaller topic docs, single-shot page failure diagnostics, E106 ORDER BY id DESC, Reverse in scope, migrate rename.**

45 attempts: 15 tasks, 1 stacks (kumi), 3 models. First attempt started 2026-12-29T00:11:40Z, the last one 2026-12-29T02:50:26Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6.2-sol`, codex-cli 0.180.0: 15 of 15 cells have an attempt (complete)
- `antigravity:gemini-4-neon`, 1.5.28: 15 of 15 cells have an attempt (complete)
- `grok:grok-4.7-build-fast`, grok 1.0.121 (29e2cd0dffd3) [alpha]: 15 of 15 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- The cost of 30 attempts is unknown (no price for the model, or the tool reported no tokens).

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| antigravity:gemini-4-neon | kumi | 15 of 15 | 100 % (80 %–100 %) | 2.1 min (2.1 min) | – (–) | 2.9 s | 0.07 | 0 | 0 | 0 | $0.000 (+15 unknown) |
| codex:gpt-6.2-sol | kumi | 15 of 15 | 100 % (80 %–100 %) | 37 s (37 s) | $0.065 ($0.065) | 1.5 s | 0.13 | 0 | 0 | 0 | $1.01 |
| grok:grok-4.7-build-fast | kumi | 14 of 15 | 93 % (70 %–99 %) | 4.8 min (4.5 min) | – (–) | 12.2 s | 0.00 | 1 | 0 | 1 error | $0.000 (+15 unknown) |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| bulk-send | multi-feature | hard | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| credit-notes | multi-feature | hard | 1/1 |
| customer-statement | multi-feature | hard | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **15/15** |

### antigravity:gemini-4-neon

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| bulk-send | multi-feature | hard | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| credit-notes | multi-feature | hard | 1/1 |
| customer-statement | multi-feature | hard | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **15/15** |

### grok:grok-4.7-build-fast

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| bulk-send | multi-feature | hard | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| credit-notes | multi-feature | hard | 1/1 |
| customer-statement | multi-feature | hard | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 0/1 ⚑ |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **14/15** |

⚑ at least one false green.

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6.2-sol

| Task | kumi |
|---|---|
| accountant-role | 47 s, $0.075 |
| bulk-send | 69 s, $0.094 |
| copy-lines | 37 s, $0.069 |
| create-invoice | 27 s, $0.065 |
| credit-notes | 77 s, $0.091 |
| customer-statement | 68 s, $0.083 |
| customers-page | 34 s, $0.063 |
| delete-line | 32 s, $0.051 |
| draft-only-lines | 23 s, $0.054 |
| due-dates | 63 s, $0.098 |
| list-order-bug | 20 s, $0.057 |
| list-pagination | 26 s, $0.039 |
| payments | 40 s, $0.054 |
| rename-lines-table | 26 s, $0.052 |
| slow-list | 46 s, $0.068 |

### antigravity:gemini-4-neon

| Task | kumi |
|---|---|
| accountant-role | 114 s, – |
| bulk-send | 2.1 min, – |
| copy-lines | 117 s, – |
| create-invoice | 86 s, – |
| credit-notes | 2.9 min, – |
| customer-statement | 3.2 min, – |
| customers-page | 2.1 min, – |
| delete-line | 62 s, – |
| draft-only-lines | 54 s, – |
| due-dates | 3.3 min, – |
| list-order-bug | 65 s, – |
| list-pagination | 2.3 min, – |
| payments | 2.3 min, – |
| rename-lines-table | 83 s, – |
| slow-list | 3.0 min, – |

### grok:grok-4.7-build-fast

| Task | kumi |
|---|---|
| accountant-role | 5.3 min, – |
| bulk-send | 7.8 min, – |
| copy-lines | 4.8 min, – |
| create-invoice | 4.2 min, – |
| credit-notes | 7.2 min, – |
| customer-statement | 6.4 min, – |
| customers-page | 3.5 min, – |
| delete-line | 3.9 min, – |
| draft-only-lines | 2.8 min, – |
| due-dates | 3.6 min, – |
| list-order-bug | 104 s, – |
| list-pagination | 6.9 min, – |
| payments | 6.8 min, – |
| rename-lines-table | 118 s, – |
| slow-list | 6.3 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| kumi | 45 | 1 | 1 | 0 | 2 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 24 s, $0.046 |
| bug | 1/1, 20 s, $0.057 |
| cross-cutting | 1/1, 47 s, $0.075 |
| endpoint | 2/2, 29 s, $0.058 |
| multi-feature | 3/3, 69 s, $0.091 |
| page | 1/1, 34 s, $0.063 |
| performance | 1/1, 46 s, $0.068 |
| refactor | 1/1, 26 s, $0.052 |
| schema | 1/1, 63 s, $0.098 |
| trap | 2/2, 39 s, $0.062 |

### antigravity:gemini-4-neon

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 97 s, – |
| bug | 1/1, 65 s, – |
| cross-cutting | 1/1, 114 s, – |
| endpoint | 2/2, 74 s, – |
| multi-feature | 3/3, 2.9 min, – |
| page | 1/1, 2.1 min, – |
| performance | 1/1, 3.0 min, – |
| refactor | 1/1, 83 s, – |
| schema | 1/1, 3.3 min, – |
| trap | 2/2, 2.1 min, – |

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 1/2, 4.9 min, –, 1 false green |
| bug | 1/1, 104 s, – |
| cross-cutting | 1/1, 5.3 min, – |
| endpoint | 2/2, 4.1 min, – |
| multi-feature | 3/3, 7.2 min, – |
| page | 1/1, 3.5 min, – |
| performance | 1/1, 6.3 min, – |
| refactor | 1/1, 118 s, – |
| schema | 1/1, 3.6 min, – |
| trap | 2/2, 5.8 min, – |

## Not solved, stack by stack

Every cell with an attempt that did not solve its task. ⚑: the stack's own checks were green (a false green). Red: the agent stopped with the project's own checks failing. Changed nothing: the agent stopped without changing a file, so the green checks are those of the starting state and say nothing about the stack's checks. The checks are the hidden ones that failed (the first four).

### kumi: 1 of 45 attempts not solved

| Model | Task | Not solved |  | Agent stopped by | Hidden checks passed | Failed |
|---|---|---|---|---|---|---|
| grok:grok-4.7-build-fast | list-pagination | 1 of 1 | ⚑ changed nothing | error | 48/73 | pages: an id of another user's invoice as before; pages: another user's pages hold only their invoices; pages: before above every id; pages: before with the default limit; and 21 more |

## Hidden checks that failed, by name

Each check that failed in at least one attempt, with the stacks it failed on (all models).

| Task | Check | Failed on |
|---|---|---|
| list-pagination | pages: an id of another user's invoice as before | kumi |
| list-pagination | pages: another user's pages hold only their invoices | kumi |
| list-pagination | pages: before above every id | kumi |
| list-pagination | pages: before with the default limit | kumi |
| list-pagination | pages: the first page | kumi |
| list-pagination | pages: the second page | kumi |
| list-pagination | refusals: before=-3 is rejected | kumi |
| list-pagination | refusals: before=0 is rejected | kumi |
| list-pagination | refusals: before=1.5 is rejected | kumi |
| list-pagination | refusals: before=abc is rejected | kumi |
| list-pagination | spec 4 list: list | kumi |
| list-pagination | spec 4 list: list of another user | kumi |
| list-pagination | spec 4 list: list?limit=1 | kumi |
| list-pagination | spec 4 list: list?limit=100 | kumi |
| list-pagination | spec 4 list: list?limit=20 | kumi |
| list-pagination | the end: a last page that is exactly full has next_before null | kumi |
| list-pagination | the end: a last page that is exactly full: the invoices | kumi |
| list-pagination | the end: everything on one page has next_before null | kumi |
| list-pagination | the end: nothing older than the oldest | kumi |
| list-pagination | walking: pages of 30 return every invoice once, newest first | kumi |
| list-pagination | walking: pages of 30: as many pages as needed and no empty one | kumi |
| list-pagination | walking: pages of 50 return every invoice once, newest first | kumi |
| list-pagination | walking: pages of 50: as many pages as needed and no empty one | kumi |
| list-pagination | walking: pages of 7 return every invoice once, newest first | kumi |
| list-pagination | walking: pages of 7: as many pages as needed and no empty one | kumi |

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.0 and 12.2, median 3.4, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 45.3 min in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| kumi | 45 | 117 s | 2.9 s | 2 % | 1.0 s (0.1–2.3) | 2121 MB | 3.4 |


## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 15 attempts. With that many, two stacks have to differ by about 36 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
