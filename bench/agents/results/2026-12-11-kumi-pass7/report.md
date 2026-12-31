# Agents on the same tasks, stack by stack

45 attempts: 15 tasks, 1 stacks (kumi), 3 models. First attempt started 2026-12-11T13:25:29Z, the last one 2026-12-11T15:32:13Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6.2-sol`, codex-cli 0.177.1: 15 of 15 cells have an attempt (complete)
- `antigravity:gemini-4-neon`, 1.5.28: 15 of 15 cells have an attempt (complete)
- `grok:grok-4.7-build-fast`, grok 1.0.106 (f5c6f2a85b5a) [alpha]: 15 of 15 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- The cost of 30 attempts is unknown (no price for the model, or the tool reported no tokens).

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| antigravity:gemini-4-neon | kumi | 15 of 15 | 100 % (80 %–100 %) | 2.0 min (2.0 min) | – (–) | 2.6 s | 0.07 | 0 | 0 | 0 | $0.000 (+15 unknown) |
| codex:gpt-6.2-sol | kumi | 15 of 15 | 100 % (80 %–100 %) | 45 s (45 s) | $0.074 ($0.074) | 1.3 s | 0.20 | 0 | 0 | 0 | $1.15 |
| grok:grok-4.7-build-fast | kumi | 15 of 15 | 100 % (80 %–100 %) | 5.1 min (5.1 min) | – (–) | 13.1 s | 0.07 | 0 | 0 | 0 | $0.000 (+15 unknown) |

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
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **15/15** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6.2-sol

| Task | kumi |
|---|---|
| accountant-role | 61 s, $0.089 |
| bulk-send | 91 s, $0.121 |
| copy-lines | 36 s, $0.052 |
| create-invoice | 28 s, $0.067 |
| credit-notes | 80 s, $0.143 |
| customer-statement | 73 s, $0.077 |
| customers-page | 34 s, $0.040 |
| delete-line | 33 s, $0.050 |
| draft-only-lines | 26 s, $0.060 |
| due-dates | 67 s, $0.078 |
| list-order-bug | 21 s, $0.048 |
| list-pagination | 49 s, $0.082 |
| payments | 43 s, $0.074 |
| rename-lines-table | 45 s, $0.052 |
| slow-list | 58 s, $0.119 |

### antigravity:gemini-4-neon

| Task | kumi |
|---|---|
| accountant-role | 105 s, – |
| bulk-send | 2.7 min, – |
| copy-lines | 95 s, – |
| create-invoice | 2.0 min, – |
| credit-notes | 2.8 min, – |
| customer-statement | 2.2 min, – |
| customers-page | 110 s, – |
| delete-line | 88 s, – |
| draft-only-lines | 55 s, – |
| due-dates | 3.4 min, – |
| list-order-bug | 70 s, – |
| list-pagination | 2.2 min, – |
| payments | 2.5 min, – |
| rename-lines-table | 79 s, – |
| slow-list | 2.3 min, – |

### grok:grok-4.7-build-fast

| Task | kumi |
|---|---|
| accountant-role | 5.7 min, – |
| bulk-send | 7.6 min, – |
| copy-lines | 3.7 min, – |
| create-invoice | 3.3 min, – |
| credit-notes | 10.1 min, – |
| customer-statement | 5.1 min, – |
| customers-page | 5.1 min, – |
| delete-line | 4.6 min, – |
| draft-only-lines | 2.4 min, – |
| due-dates | 6.9 min, – |
| list-order-bug | 59 s, – |
| list-pagination | 4.4 min, – |
| payments | 8.1 min, – |
| rename-lines-table | 2.6 min, – |
| slow-list | 8.0 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| kumi | 45 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 38 s, $0.071 |
| bug | 1/1, 21 s, $0.048 |
| cross-cutting | 1/1, 61 s, $0.089 |
| endpoint | 2/2, 30 s, $0.059 |
| multi-feature | 3/3, 80 s, $0.121 |
| page | 1/1, 34 s, $0.040 |
| performance | 1/1, 58 s, $0.119 |
| refactor | 1/1, 45 s, $0.052 |
| schema | 1/1, 67 s, $0.078 |
| trap | 2/2, 40 s, $0.063 |

### antigravity:gemini-4-neon

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 94 s, – |
| bug | 1/1, 70 s, – |
| cross-cutting | 1/1, 105 s, – |
| endpoint | 2/2, 105 s, – |
| multi-feature | 3/3, 2.7 min, – |
| page | 1/1, 110 s, – |
| performance | 1/1, 2.3 min, – |
| refactor | 1/1, 79 s, – |
| schema | 1/1, 3.4 min, – |
| trap | 2/2, 2.0 min, – |

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 3.4 min, – |
| bug | 1/1, 59 s, – |
| cross-cutting | 1/1, 5.7 min, – |
| endpoint | 2/2, 3.9 min, – |
| multi-feature | 3/3, 7.6 min, – |
| page | 1/1, 5.1 min, – |
| performance | 1/1, 8.0 min, – |
| refactor | 1/1, 2.6 min, – |
| schema | 1/1, 6.9 min, – |
| trap | 2/2, 5.9 min, – |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.5 and 14.8, median 1.0, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| kumi | 45 | 110 s | 2.6 s | 2 % | 13.2 s (0.1–16.1) | 2119 MB | 1.0 |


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
