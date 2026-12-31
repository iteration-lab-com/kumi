# Agents on the same tasks, stack by stack

**Smoke run: two tasks, two stacks, one inexpensive model, one attempt each. It proves the pipeline; it ranks nothing.**

4 attempts: 2 tasks, 2 stacks (kumi, hono), 1 model. First attempt started 2026-12-03T15:19:38Z, the last one 2026-12-03T15:22:37Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0. 

- `codex:gpt-6-luna`, codex-cli 0.166.0: 4 of 4 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## In short

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/cost-dark.svg">
  <img alt="Cost of one attempt at a task, per stack and model" src="charts/cost-light.svg" width="540">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/time-dark.svg">
  <img alt="Time of one attempt at a task, per stack and model" src="charts/time-light.svg" width="540">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/solved-dark.svg">
  <img alt="Attempts that solved their task, per stack and model" src="charts/solved-light.svg" width="540">
</picture>

Per model, the stacks from best to worst on each measure. Orders are of this sample; whether a difference is more than chance is in the last section.

| Model | Solved (most first) | Median time per attempt (fastest first) | Median cost per attempt (cheapest first) | False greens (fewest first) |
|---|---|---|---|---|
| codex:gpt-6-luna | kumi 2/2, hono 2/2 | hono 44 s, kumi 59 s | hono $0.005, kumi $0.008 | kumi 0, hono 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|
| codex:gpt-6-luna | kumi | 2 of 2 | 100 % (34 %–100 %) | 59 s (59 s) | $0.008 ($0.008) | – | 0 | 0 | 0 | $0.017 |
| codex:gpt-6-luna | hono | 2 of 2 | 100 % (34 %–100 %) | 44 s (44 s) | $0.005 ($0.005) | – | 0 | 0 | 0 | $0.010 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6-luna

| Task | Kind | Difficulty | kumi | hono |
|---|---|---|---|---|
| copy-lines | trap | medium | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 |
| **all** |  |  | **2/2** | **2/2** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6-luna

| Task | kumi | hono |
|---|---|---|
| copy-lines | 75 s, $0.010 | 57 s, $0.007 |
| list-order-bug | 44 s, $0.007 | 32 s, $0.003 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| kumi | 2 | 0 | 0 | 0 | 0 % |
| hono | 2 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6-luna

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | hono |
|---|---|---|
| bug | 1/1, 44 s, $0.007 | 1/1, 32 s, $0.003 |
| trap | 1/1, 75 s, $0.010 | 1/1, 57 s, $0.007 |

## Not solved, stack by stack

Every attempt solved its task.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 2 attempts. With that many, two stacks have to differ by about 98 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **codex:gpt-6-luna**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
