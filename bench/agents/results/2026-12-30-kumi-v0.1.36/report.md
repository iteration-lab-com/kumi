# Agents on the same tasks, stack by stack

**Kumi v0.1.36 (Rust 1.101.0): schema/*.sql, parallel migrations, sharp AGENTS.md & short guide, single-command --help, blank list item 422, Json error hints, across all 4 frontier providers.**

60 attempts: 15 tasks, 1 stacks (kumi), 4 models. First attempt started 2026-12-30T02:37:04Z, the last one 2026-12-30T04:26:07Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `claude:claude-sonnet-5-5`, 2.1.358 (Claude Code): 15 of 15 cells have an attempt (complete)
- `codex:gpt-6.2-sol`, codex-cli 0.180.0: 15 of 15 cells have an attempt (complete)
- `antigravity:gemini-4-neon`, 1.5.28: 15 of 15 cells have an attempt (complete)
- `grok:grok-4.7-build-fast`, grok 1.0.122 (6601fc1d2a9d) [alpha]: 15 of 15 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- `claude:claude-sonnet-5-5`: the tool's own figure for the same 15 attempts adds up to $1.24; the price table gives $1.24 (the same).
- The cost of 30 attempts is unknown (no price for the model, or the tool reported no tokens).

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| antigravity:gemini-4-neon | kumi | 15 of 15 | 100 % (80 %–100 %) | 119 s (119 s) | – (–) | 2.7 s | 0.07 | 0 | 0 | 0 | $0.000 (+15 unknown) |
| claude:claude-sonnet-5-5 | kumi | 15 of 15 | 100 % (80 %–100 %) | 16 s (16 s) | $0.078 ($0.078) | 1.0 s | 0.33 | 0 | 0 | 0 | $1.24 |
| codex:gpt-6.2-sol | kumi | 15 of 15 | 100 % (80 %–100 %) | 41 s (41 s) | $0.054 ($0.054) | 1.5 s | 0.13 | 0 | 0 | 0 | $0.793 |
| grok:grok-4.7-build-fast | kumi | 15 of 15 | 100 % (80 %–100 %) | 4.6 min (4.6 min) | – (–) | 9.0 s | 0.00 | 0 | 0 | 0 | $0.000 (+15 unknown) |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### claude:claude-sonnet-5-5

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
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **15/15** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### claude:claude-sonnet-5-5

| Task | kumi |
|---|---|
| accountant-role | 20 s, $0.105 |
| bulk-send | 26 s, $0.092 |
| copy-lines | 16 s, $0.060 |
| create-invoice | 12 s, $0.051 |
| credit-notes | 28 s, $0.101 |
| customer-statement | 32 s, $0.122 |
| customers-page | 14 s, $0.055 |
| delete-line | 11 s, $0.051 |
| draft-only-lines | 17 s, $0.101 |
| due-dates | 26 s, $0.130 |
| list-order-bug | 7 s, $0.065 |
| list-pagination | 12 s, $0.078 |
| payments | 17 s, $0.066 |
| rename-lines-table | 13 s, $0.088 |
| slow-list | 9 s, $0.073 |

### codex:gpt-6.2-sol

| Task | kumi |
|---|---|
| accountant-role | 50 s, $0.069 |
| bulk-send | 68 s, $0.062 |
| copy-lines | 41 s, $0.043 |
| create-invoice | 29 s, $0.034 |
| credit-notes | 75 s, $0.089 |
| customer-statement | 71 s, $0.084 |
| customers-page | 31 s, $0.029 |
| delete-line | 32 s, $0.043 |
| draft-only-lines | 33 s, $0.037 |
| due-dates | 48 s, $0.059 |
| list-order-bug | 20 s, $0.026 |
| list-pagination | 33 s, $0.042 |
| payments | 47 s, $0.056 |
| rename-lines-table | 26 s, $0.054 |
| slow-list | 62 s, $0.066 |

### antigravity:gemini-4-neon

| Task | kumi |
|---|---|
| accountant-role | 106 s, – |
| bulk-send | 2.5 min, – |
| copy-lines | 105 s, – |
| create-invoice | 119 s, – |
| credit-notes | 3.2 min, – |
| customer-statement | 2.4 min, – |
| customers-page | 110 s, – |
| delete-line | 79 s, – |
| draft-only-lines | 51 s, – |
| due-dates | 2.7 min, – |
| list-order-bug | 60 s, – |
| list-pagination | 2.6 min, – |
| payments | 2.5 min, – |
| rename-lines-table | 80 s, – |
| slow-list | 4.7 min, – |

### grok:grok-4.7-build-fast

| Task | kumi |
|---|---|
| accountant-role | 3.4 min, – |
| bulk-send | 6.8 min, – |
| copy-lines | 4.1 min, – |
| create-invoice | 4.7 min, – |
| credit-notes | 5.8 min, – |
| customer-statement | 5.8 min, – |
| customers-page | 3.2 min, – |
| delete-line | 4.4 min, – |
| draft-only-lines | 2.4 min, – |
| due-dates | 4.6 min, – |
| list-order-bug | 64 s, – |
| list-pagination | 5.5 min, – |
| payments | 5.5 min, – |
| rename-lines-table | 2.5 min, – |
| slow-list | 8.9 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| kumi | 60 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### claude:claude-sonnet-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 14 s, $0.089 |
| bug | 1/1, 7 s, $0.065 |
| cross-cutting | 1/1, 20 s, $0.105 |
| endpoint | 2/2, 12 s, $0.051 |
| multi-feature | 3/3, 28 s, $0.101 |
| page | 1/1, 14 s, $0.055 |
| performance | 1/1, 9 s, $0.073 |
| refactor | 1/1, 13 s, $0.088 |
| schema | 1/1, 26 s, $0.130 |
| trap | 2/2, 16 s, $0.063 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 33 s, $0.039 |
| bug | 1/1, 20 s, $0.026 |
| cross-cutting | 1/1, 50 s, $0.069 |
| endpoint | 2/2, 30 s, $0.039 |
| multi-feature | 3/3, 71 s, $0.084 |
| page | 1/1, 31 s, $0.029 |
| performance | 1/1, 62 s, $0.066 |
| refactor | 1/1, 26 s, $0.054 |
| schema | 1/1, 48 s, $0.059 |
| trap | 2/2, 44 s, $0.050 |

### antigravity:gemini-4-neon

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 103 s, – |
| bug | 1/1, 60 s, – |
| cross-cutting | 1/1, 106 s, – |
| endpoint | 2/2, 99 s, – |
| multi-feature | 3/3, 2.5 min, – |
| page | 1/1, 110 s, – |
| performance | 1/1, 4.7 min, – |
| refactor | 1/1, 80 s, – |
| schema | 1/1, 2.7 min, – |
| trap | 2/2, 2.1 min, – |

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 4.0 min, – |
| bug | 1/1, 64 s, – |
| cross-cutting | 1/1, 3.4 min, – |
| endpoint | 2/2, 4.5 min, – |
| multi-feature | 3/3, 5.8 min, – |
| page | 1/1, 3.2 min, – |
| performance | 1/1, 8.9 min, – |
| refactor | 1/1, 2.5 min, – |
| schema | 1/1, 4.6 min, – |
| trap | 2/2, 4.8 min, – |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.0 and 1.5, median 0.5, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| kumi | 60 | 66 s | 2.0 s | 3 % | 0.9 s (0.1–1.3) | 1108 MB | 0.5 |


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
