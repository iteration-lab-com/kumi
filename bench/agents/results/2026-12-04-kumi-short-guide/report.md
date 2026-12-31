# Agents on the same tasks, stack by stack

**Kumi only, with two things changed since results/2026-12-03: the framework's short guide in the prompt instead of the complete one, and a checker that says more (an example may show a refused input, a seed is held to the invariants before the call, 401 and 403 have one name each, more fix lines). The same twelve tasks, one attempt per model; to be read beside the Kumi rows of that run. It cannot say which of the two changes did what.**

60 attempts: 12 tasks, 1 stacks (kumi), 5 models. First attempt started 2026-12-04T03:28:12Z, the last one 2026-12-04T04:31:53Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6-luna`, codex-cli 0.166.0: 12 of 12 cells have an attempt (complete)
- `claude:claude-haiku-5-5`, 2.1.325 (Claude Code): 12 of 12 cells have an attempt (complete)
- `claude:claude-sonnet-5-5`, 2.1.325 (Claude Code): 12 of 12 cells have an attempt (complete)
- `codex:gpt-6.2-sol`, codex-cli 0.166.0: 12 of 12 cells have an attempt (complete)
- `claude:claude-opus-5-5`, 2.1.325 (Claude Code): 12 of 12 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- `claude:claude-haiku-5-5`: the tool's own figure for the same 12 attempts adds up to $0.172; the price table gives $0.172 (the same).
- `claude:claude-sonnet-5-5`: the tool's own figure for the same 12 attempts adds up to $1.14; the price table gives $1.14 (the same).
- `claude:claude-opus-5-5`: the tool's own figure for the same 12 attempts adds up to $3.39; the price table gives $3.39 (the same).

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## Beside the run of 2026-12-03

The rows marked `2026-12-03` are from [that run](../2026-12-03/report.md): other attempts, made at another time. **They are not a rerun.** What differs between the two runs is in the note at the top of this report; that run's note: "Every task on every stack, one model after another, on subscription logins; dollars are what the same tokens cost at API list prices. The machine was doing other work throughout: see the load per attempt.".
**axum, express, hono, rails were not run again**: their rows are the earlier run's, on the tasks and models of this one. A difference between a row of this run and a row of the earlier one is a difference between two runs as well as between two stacks.

### codex:gpt-6-luna

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens |
|---|---|---|---|---|---|---|
| kumi | this run | 12 of 12 | 56 s | $0.007 | 0.83 | 0 |
| kumi | 2026-12-03 | 22 of 24 | 59 s | $0.007 | 1.33 | 2 |
| axum | 2026-12-03 | 24 of 24 | 56 s | $0.005 | 0.62 | 0 |
| express | 2026-12-03 | 24 of 24 | 42 s | $0.004 | 0.42 | 0 |
| hono | 2026-12-03 | 24 of 24 | 47 s | $0.004 | 0.50 | 0 |
| rails | 2026-12-03 | 24 of 24 | 47 s | $0.004 | 0.62 | 0 |

### claude:claude-haiku-5-5

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens |
|---|---|---|---|---|---|---|
| kumi | this run | 12 of 12 | 39 s | $0.011 | 0.50 | 0 |
| kumi | 2026-12-03 | 24 of 24 | 50 s | $0.016 | 0.71 | 0 |
| axum | 2026-12-03 | 24 of 24 | 44 s | $0.013 | 0.54 | 0 |
| express | 2026-12-03 | 24 of 24 | 30 s | $0.009 | 0.12 | 0 |
| hono | 2026-12-03 | 24 of 24 | 32 s | $0.010 | 0.21 | 0 |
| rails | 2026-12-03 | 23 of 24 | 38 s | $0.010 | 0.25 | 1 |

### claude:claude-sonnet-5-5

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens |
|---|---|---|---|---|---|---|
| kumi | this run | 12 of 12 | 19 s | $0.087 | 0.33 | 0 |
| kumi | 2026-12-03 | 24 of 24 | 16 s | $0.138 | 0.58 | 0 |
| axum | 2026-12-03 | 24 of 24 | 23 s | $0.087 | 0.25 | 0 |
| express | 2026-12-03 | 24 of 24 | 16 s | $0.066 | 0.08 | 0 |
| hono | 2026-12-03 | 24 of 24 | 18 s | $0.076 | 0.33 | 0 |
| rails | 2026-12-03 | 24 of 24 | 19 s | $0.065 | 0.25 | 0 |

### codex:gpt-6.2-sol

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens |
|---|---|---|---|---|---|---|
| kumi | this run | 12 of 12 | 69 s | $0.105 | 0.25 | 0 |
| kumi | 2026-12-03 | 16 of 16 | 63 s | $0.107 | 0.38 | 0 |
| axum | 2026-12-03 | 16 of 16 | 57 s | $0.071 | 0.12 | 0 |
| express | 2026-12-03 | 15 of 15 | 43 s | $0.067 | 0.20 | 0 |
| hono | 2026-12-03 | 15 of 15 | 44 s | $0.072 | 0.33 | 0 |
| rails | 2026-12-03 | 15 of 15 | 46 s | $0.074 | 0.07 | 0 |

### claude:claude-opus-5-5

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens |
|---|---|---|---|---|---|---|
| kumi | this run | 12 of 12 | 43 s | $0.250 | 0.67 | 0 |
| kumi | 2026-12-03 | 12 of 12 | 45 s | $0.417 | 0.42 | 0 |
| axum | 2026-12-03 | 12 of 12 | 49 s | $0.329 | 0.83 | 0 |
| express | 2026-12-03 | 12 of 12 | 30 s | $0.193 | 0.08 | 0 |
| hono | 2026-12-03 | 12 of 12 | 29 s | $0.191 | 0.33 | 0 |
| rails | 2026-12-03 | 12 of 12 | 41 s | $0.236 | 0.17 | 0 |

A failed check round is a run of the project's own build, check or tests by the agent that failed (counted from the transcripts, the same way for every stack; see `bench_agents/rounds.py`).

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| claude:claude-haiku-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 39 s (39 s) | $0.011 ($0.011) | 3.2 s | 0.50 | 0 | 0 | 0 | $0.172 |
| claude:claude-opus-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 43 s (43 s) | $0.250 ($0.250) | 4.0 s | 0.67 | 0 | 0 | 0 | $3.39 |
| claude:claude-sonnet-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 19 s (19 s) | $0.087 ($0.087) | 2.8 s | 0.33 | 0 | 0 | 0 | $1.13 |
| codex:gpt-6-luna | kumi | 12 of 12 | 100 % (76 %–100 %) | 56 s (56 s) | $0.007 ($0.007) | 2.7 s | 0.83 | 0 | 0 | 0 | $0.093 |
| codex:gpt-6.2-sol | kumi | 12 of 12 | 100 % (76 %–100 %) | 69 s (69 s) | $0.105 ($0.105) | 3.7 s | 0.25 | 0 | 0 | 0 | $1.33 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6-luna

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **12/12** |

### claude:claude-haiku-5-5

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **12/12** |

### claude:claude-sonnet-5-5

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **12/12** |

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **12/12** |

### claude:claude-opus-5-5

| Task | Kind | Difficulty | kumi |
|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 |
| copy-lines | trap | medium | 1/1 |
| create-invoice | endpoint | easy | 1/1 |
| customers-page | page | medium | 1/1 |
| delete-line | endpoint | medium | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 |
| due-dates | schema | medium | 1/1 |
| list-order-bug | bug | easy | 1/1 |
| list-pagination | behaviour | medium | 1/1 |
| payments | trap | hard | 1/1 |
| rename-lines-table | refactor | medium | 1/1 |
| slow-list | performance | hard | 1/1 |
| **all** |  |  | **12/12** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6-luna

| Task | kumi |
|---|---|
| accountant-role | 2.1 min, $0.010 |
| copy-lines | 101 s, $0.010 |
| create-invoice | 33 s, $0.006 |
| customers-page | 62 s, $0.008 |
| delete-line | 73 s, $0.007 |
| draft-only-lines | 42 s, $0.003 |
| due-dates | 3.1 min, $0.015 |
| list-order-bug | 24 s, $0.006 |
| list-pagination | 50 s, $0.007 |
| payments | 76 s, $0.007 |
| rename-lines-table | 49 s, $0.009 |
| slow-list | 37 s, $0.005 |

### claude:claude-haiku-5-5

| Task | kumi |
|---|---|
| accountant-role | 58 s, $0.019 |
| copy-lines | 39 s, $0.011 |
| create-invoice | 28 s, $0.009 |
| customers-page | 32 s, $0.011 |
| delete-line | 34 s, $0.011 |
| draft-only-lines | 16 s, $0.006 |
| due-dates | 2.4 min, $0.043 |
| list-order-bug | 20 s, $0.006 |
| list-pagination | 39 s, $0.012 |
| payments | 47 s, $0.015 |
| rename-lines-table | 66 s, $0.020 |
| slow-list | 72 s, $0.009 |

### claude:claude-sonnet-5-5

| Task | kumi |
|---|---|
| accountant-role | 29 s, $0.134 |
| copy-lines | 20 s, $0.095 |
| create-invoice | 14 s, $0.079 |
| customers-page | 18 s, $0.101 |
| delete-line | 21 s, $0.097 |
| draft-only-lines | 12 s, $0.068 |
| due-dates | 40 s, $0.183 |
| list-order-bug | 11 s, $0.061 |
| list-pagination | 20 s, $0.081 |
| payments | 19 s, $0.092 |
| rename-lines-table | 13 s, $0.077 |
| slow-list | 12 s, $0.065 |

### codex:gpt-6.2-sol

| Task | kumi |
|---|---|
| accountant-role | 98 s, $0.150 |
| copy-lines | 66 s, $0.099 |
| create-invoice | 74 s, $0.171 |
| customers-page | 38 s, $0.079 |
| delete-line | 44 s, $0.091 |
| draft-only-lines | 40 s, $0.115 |
| due-dates | 83 s, $0.193 |
| list-order-bug | 24 s, $0.031 |
| list-pagination | 73 s, $0.093 |
| payments | 85 s, $0.114 |
| rename-lines-table | 40 s, $0.086 |
| slow-list | 71 s, $0.111 |

### claude:claude-opus-5-5

| Task | kumi |
|---|---|
| accountant-role | 56 s, $0.390 |
| copy-lines | 41 s, $0.259 |
| create-invoice | 34 s, $0.241 |
| customers-page | 26 s, $0.226 |
| delete-line | 30 s, $0.218 |
| draft-only-lines | 21 s, $0.184 |
| due-dates | 80 s, $0.507 |
| list-order-bug | 22 s, $0.160 |
| list-pagination | 46 s, $0.307 |
| payments | 47 s, $0.316 |
| rename-lines-table | 46 s, $0.357 |
| slow-list | 47 s, $0.225 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| kumi | 60 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6-luna

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 46 s, $0.005 |
| bug | 1/1, 24 s, $0.006 |
| cross-cutting | 1/1, 2.1 min, $0.010 |
| endpoint | 2/2, 53 s, $0.007 |
| page | 1/1, 62 s, $0.008 |
| performance | 1/1, 37 s, $0.005 |
| refactor | 1/1, 49 s, $0.009 |
| schema | 1/1, 3.1 min, $0.015 |
| trap | 2/2, 88 s, $0.009 |

### claude:claude-haiku-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 27 s, $0.009 |
| bug | 1/1, 20 s, $0.006 |
| cross-cutting | 1/1, 58 s, $0.019 |
| endpoint | 2/2, 31 s, $0.010 |
| page | 1/1, 32 s, $0.011 |
| performance | 1/1, 72 s, $0.009 |
| refactor | 1/1, 66 s, $0.020 |
| schema | 1/1, 2.4 min, $0.043 |
| trap | 2/2, 43 s, $0.013 |

### claude:claude-sonnet-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 16 s, $0.074 |
| bug | 1/1, 11 s, $0.061 |
| cross-cutting | 1/1, 29 s, $0.134 |
| endpoint | 2/2, 18 s, $0.088 |
| page | 1/1, 18 s, $0.101 |
| performance | 1/1, 12 s, $0.065 |
| refactor | 1/1, 13 s, $0.077 |
| schema | 1/1, 40 s, $0.183 |
| trap | 2/2, 20 s, $0.094 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 56 s, $0.104 |
| bug | 1/1, 24 s, $0.031 |
| cross-cutting | 1/1, 98 s, $0.150 |
| endpoint | 2/2, 59 s, $0.131 |
| page | 1/1, 38 s, $0.079 |
| performance | 1/1, 71 s, $0.111 |
| refactor | 1/1, 40 s, $0.086 |
| schema | 1/1, 83 s, $0.193 |
| trap | 2/2, 76 s, $0.106 |

### claude:claude-opus-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 33 s, $0.245 |
| bug | 1/1, 22 s, $0.160 |
| cross-cutting | 1/1, 56 s, $0.390 |
| endpoint | 2/2, 32 s, $0.229 |
| page | 1/1, 26 s, $0.226 |
| performance | 1/1, 47 s, $0.225 |
| refactor | 1/1, 46 s, $0.357 |
| schema | 1/1, 80 s, $0.507 |
| trap | 2/2, 44 s, $0.287 |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 2.9 and 44.1, median 11.6, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 23.3 min in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| kumi | 60 | 40 s | 3.2 s | 8 % | 1.0 s (0.2–1.8) | 510 MB | 11.6 |


## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 12 attempts. With that many, two stacks have to differ by about 40 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
