# Agents on the same tasks, stack by stack

**Blood v0.0.25 head-to-head on 15 v1 backend tasks with codex:gpt-6.2-sol.**

15 attempts: 15 tasks, 1 stacks (blood), 1 model. First attempt started 2026-12-29T02:56:57Z, the last one 2026-12-29T04:20:30Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6.2-sol`, codex-cli 0.180.0: 15 of 15 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| codex:gpt-6.2-sol | blood | 14 of 15 | 93 % (70 %–99 %) | 3.4 min (3.4 min) | $0.149 ($0.154) | 310.5 s | 0.47 | 1 | 0 | 0 | $2.90 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | blood |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| bulk-send | multi-feature | hard | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| credit-notes | multi-feature | hard | 1/1 |
| customer-statement | multi-feature | hard | 1/1 |
| customers-page | page | medium | 0/1 ⚑ |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **14/15** |

⚑ at least one false green.

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6.2-sol

| Task | blood |
|---|---|
| accountant-role | 3.5 min, $0.146 |
| bulk-send | 3.4 min, $0.143 |
| copy-lines | 4.1 min, $0.182 |
| create-invoice | 3.6 min, $0.159 |
| credit-notes | 5.0 min, $0.296 |
| customer-statement | 5.3 min, $0.254 |
| customers-page | 2.6 min, $0.131 |
| delete-line | 3.4 min, $0.172 |
| draft-only-lines | 2.9 min, $0.149 |
| due-dates | 3.6 min, $0.193 |
| list-order-bug | 2.6 min, $0.134 |
| list-pagination | 2.9 min, $0.146 |
| payments | 2.7 min, $0.142 |
| rename-lines-table | 2.4 min, $0.124 |
| slow-list | 5.6 min, $0.532 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| blood | 15 | 1 | 1 | 0 | 7 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | blood |
|---|---|
| behaviour | 2/2, 2.9 min, $0.147 |
| bug | 1/1, 2.6 min, $0.134 |
| cross-cutting | 1/1, 3.5 min, $0.146 |
| endpoint | 2/2, 3.5 min, $0.166 |
| multi-feature | 3/3, 5.0 min, $0.254 |
| page | 0/1, 2.6 min, $0.131, 1 false green |
| performance | 1/1, 5.6 min, $0.532 |
| refactor | 1/1, 2.4 min, $0.124 |
| schema | 1/1, 3.6 min, $0.193 |
| trap | 2/2, 3.4 min, $0.162 |

## Not solved, stack by stack

Every cell with an attempt that did not solve its task. ⚑: the stack's own checks were green (a false green). Red: the agent stopped with the project's own checks failing. Changed nothing: the agent stopped without changing a file, so the green checks are those of the starting state and say nothing about the stack's checks. The checks are the hidden ones that failed (the first four).

### blood: 1 of 15 attempts not solved

| Model | Task | Not solved |  | Agent stopped by | Hidden checks passed | Failed |
|---|---|---|---|---|---|---|
| codex:gpt-6.2-sol | customers-page | 1 of 1 | ⚑ |  | 76/77 | user 1: the page uses the layout |

## Hidden checks that failed, by name

Each check that failed in at least one attempt, with the stacks it failed on (all models).

| Task | Check | Failed on |
|---|---|---|
| customers-page | user 1: the page uses the layout | blood |

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 2.4 and 19.0, median 4.4, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| blood | 15 | 3.4 min | 310.5 s | 152 % | 117.5 s (111.0–181.3) | 3628 MB | 4.4 |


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
