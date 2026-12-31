# Agents on the same tasks, stack by stack

24 attempts: 12 tasks, 1 stacks (kumi), 2 models. First attempt started 2026-12-05T18:52:40Z, the last one 2026-12-05T19:19:51Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6-luna`, codex-cli 0.174.0: 12 of 12 cells have an attempt (complete)
- `codex:gpt-6.2-sol`, codex-cli 0.174.0: 12 of 12 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| codex:gpt-6-luna | kumi | 12 of 12 | 100 % (76 %–100 %) | 56 s (56 s) | $0.005 ($0.005) | 1.6 s | 0.92 | 0 | 0 | 0 | $0.071 |
| codex:gpt-6.2-sol | kumi | 12 of 12 | 100 % (76 %–100 %) | 62 s (62 s) | $0.102 ($0.102) | 15.4 s | 0.17 | 0 | 0 | 0 | $1.38 |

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

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6-luna

| Task | kumi |
|---|---|
| accountant-role | 65 s, $0.006 |
| copy-lines | 58 s, $0.007 |
| create-invoice | 49 s, $0.005 |
| customers-page | 66 s, $0.006 |
| delete-line | 54 s, $0.005 |
| draft-only-lines | 32 s, $0.005 |
| due-dates | 114 s, $0.012 |
| list-order-bug | 30 s, $0.005 |
| list-pagination | 62 s, $0.007 |
| payments | 59 s, $0.005 |
| rename-lines-table | 43 s, $0.005 |
| slow-list | 29 s, $0.003 |

### codex:gpt-6.2-sol

| Task | kumi |
|---|---|
| accountant-role | 2.1 min, $0.211 |
| copy-lines | 52 s, $0.086 |
| create-invoice | 94 s, $0.139 |
| customers-page | 40 s, $0.048 |
| delete-line | 38 s, $0.063 |
| draft-only-lines | 28 s, $0.063 |
| due-dates | 92 s, $0.107 |
| list-order-bug | 24 s, $0.053 |
| list-pagination | 93 s, $0.197 |
| payments | 83 s, $0.171 |
| rename-lines-table | 56 s, $0.097 |
| slow-list | 68 s, $0.144 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| kumi | 24 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6-luna

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 47 s, $0.006 |
| bug | 1/1, 30 s, $0.005 |
| cross-cutting | 1/1, 65 s, $0.006 |
| endpoint | 2/2, 52 s, $0.005 |
| page | 1/1, 66 s, $0.006 |
| performance | 1/1, 29 s, $0.003 |
| refactor | 1/1, 43 s, $0.005 |
| schema | 1/1, 114 s, $0.012 |
| trap | 2/2, 59 s, $0.006 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 60 s, $0.130 |
| bug | 1/1, 24 s, $0.053 |
| cross-cutting | 1/1, 2.1 min, $0.211 |
| endpoint | 2/2, 66 s, $0.101 |
| page | 1/1, 40 s, $0.048 |
| performance | 1/1, 68 s, $0.144 |
| refactor | 1/1, 56 s, $0.097 |
| schema | 1/1, 92 s, $0.107 |
| trap | 2/2, 68 s, $0.129 |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.5 and 1.4, median 0.8, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| kumi | 24 | 57 s | 1.6 s | 3 % | 12.6 s (0.1–12.9) | 651 MB | 0.8 |


## Gaps: when a provider said "not now"

An attempt that met a provider's usage or rate limit (or could not sign in) is not an attempt at the task: it is not in any table above, its time and tokens are counted nowhere, and it was made again from the start. They are listed here so that nobody takes them for failures of a stack.

| When (UTC) | Model | Cell | Kind | Try | Time lost | What the tool said | Then |
|---|---|---|---|---|---|---|---|
| 2026-12-05T19:06:24Z | claude:claude-haiku-5-5 | accountant-role · kumi | sign-in |  | – | Not logged in · Please run /login | left out the 12 attempts of this model that were still to run |
| 2026-12-05T19:06:25Z | claude:claude-sonnet-5-5 | accountant-role · kumi | sign-in |  | – | Not logged in · Please run /login | left out the 12 attempts of this model that were still to run |
| 2026-12-05T19:21:05Z | claude:claude-opus-5-5 | accountant-role · kumi | sign-in |  | – | Not logged in · Please run /login | left out the 12 attempts of this model that were still to run |

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 12 attempts. With that many, two stacks have to differ by about 40 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
