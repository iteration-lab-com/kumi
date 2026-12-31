# Agents on the same tasks, stack by stack

**Kumi v0.1.37 vs Express vs Rails (idle host, same day, Codex gpt-6.2-sol via --login).**

45 attempts: 15 tasks, 3 stacks (kumi, express, rails), 1 model. First attempt started 2026-12-31T02:43:24Z, the last one 2026-12-31T03:21:42Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6.2-sol`, codex-cli 0.180.0: 45 of 45 cells have an attempt (complete)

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

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/rounds-dark.svg">
  <img alt="Failed check rounds per attempt, per stack and model" src="charts/rounds-light.svg" width="540">
</picture>

Per model, the stacks from best to worst on each measure. Orders are of this sample; whether a difference is more than chance is in the last section.

| Model | Solved (most first) | Median time per attempt (fastest first) | Median cost per attempt (cheapest first) | False greens (fewest first) |
|---|---|---|---|---|
| codex:gpt-6.2-sol | express 15/15, kumi 15/15, rails 15/15 | kumi 34 s, express 41 s, rails 50 s | express $0.044, kumi $0.054, rails $0.064 | express 0, kumi 0, rails 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| codex:gpt-6.2-sol | express | 15 of 15 | 100 % (80 %–100 %) | 41 s (41 s) | $0.044 ($0.044) | 1.7 s | 0.13 | 0 | 0 | 0 | $0.725 |
| codex:gpt-6.2-sol | kumi | 15 of 15 | 100 % (80 %–100 %) | 34 s (34 s) | $0.054 ($0.054) | 1.2 s | 0.07 | 0 | 0 | 0 | $0.836 |
| codex:gpt-6.2-sol | rails | 15 of 15 | 100 % (80 %–100 %) | 50 s (50 s) | $0.064 ($0.064) | 3.9 s | 0.13 | 0 | 0 | 0 | $0.927 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | kumi | express | rails |
|---|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 | 1/1 |
| bulk-send | multi-feature | hard | 1/1 | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 | 1/1 |
| customer-statement | multi-feature | hard | 1/1 | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 | 1/1 |
| **all** |  |  | **15/15** | **15/15** | **15/15** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6.2-sol

| Task | kumi | express | rails |
|---|---|---|---|
| accountant-role | 40 s, $0.067 | 41 s, $0.041 | 38 s, $0.041 |
| bulk-send | 56 s, $0.072 | 62 s, $0.057 | 69 s, $0.071 |
| copy-lines | 34 s, $0.037 | 41 s, $0.041 | 50 s, $0.060 |
| create-invoice | 27 s, $0.039 | 34 s, $0.044 | 41 s, $0.065 |
| credit-notes | 74 s, $0.084 | 77 s, $0.070 | 71 s, $0.064 |
| customer-statement | 69 s, $0.070 | 69 s, $0.074 | 80 s, $0.070 |
| customers-page | 29 s, $0.054 | 35 s, $0.041 | 35 s, $0.041 |
| delete-line | 33 s, $0.042 | 32 s, $0.034 | 30 s, $0.032 |
| draft-only-lines | 26 s, $0.026 | 29 s, $0.036 | 26 s, $0.028 |
| due-dates | 63 s, $0.080 | 56 s, $0.055 | 2.0 min, $0.117 |
| list-order-bug | 18 s, $0.057 | 21 s, $0.029 | 24 s, $0.033 |
| list-pagination | 27 s, $0.040 | 42 s, $0.064 | 45 s, $0.050 |
| payments | 42 s, $0.078 | 44 s, $0.050 | 50 s, $0.079 |
| rename-lines-table | 24 s, $0.039 | 29 s, $0.035 | 75 s, $0.085 |
| slow-list | 43 s, $0.052 | 54 s, $0.055 | 81 s, $0.090 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| express | 15 | 0 | 0 | 0 | 0 % |
| kumi | 15 | 0 | 0 | 0 | 0 % |
| rails | 15 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express | rails |
|---|---|---|---|
| behaviour | 2/2, 27 s, $0.033 | 2/2, 35 s, $0.050 | 2/2, 36 s, $0.039 |
| bug | 1/1, 18 s, $0.057 | 1/1, 21 s, $0.029 | 1/1, 24 s, $0.033 |
| cross-cutting | 1/1, 40 s, $0.067 | 1/1, 41 s, $0.041 | 1/1, 38 s, $0.041 |
| endpoint | 2/2, 30 s, $0.041 | 2/2, 33 s, $0.039 | 2/2, 35 s, $0.048 |
| multi-feature | 3/3, 69 s, $0.072 | 3/3, 69 s, $0.070 | 3/3, 71 s, $0.070 |
| page | 1/1, 29 s, $0.054 | 1/1, 35 s, $0.041 | 1/1, 35 s, $0.041 |
| performance | 1/1, 43 s, $0.052 | 1/1, 54 s, $0.055 | 1/1, 81 s, $0.090 |
| refactor | 1/1, 24 s, $0.039 | 1/1, 29 s, $0.035 | 1/1, 75 s, $0.085 |
| schema | 1/1, 63 s, $0.080 | 1/1, 56 s, $0.055 | 1/1, 2.0 min, $0.117 |
| trap | 2/2, 38 s, $0.057 | 2/2, 42 s, $0.046 | 2/2, 50 s, $0.070 |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.1 and 1.7, median 0.4, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| express | 15 | 41 s | 1.7 s | 4 % | 1.7 s (1.7–1.8) | 536 MB | 0.4 |
| kumi | 15 | 34 s | 1.2 s | 4 % | 0.9 s (0.1–1.1) | 558 MB | 0.5 |
| rails | 15 | 50 s | 3.9 s | 8 % | 3.0 s (3.0–6.1) | 649 MB | 0.4 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 4 % and 8 % of the wall time. Per attempt, median: rails 3.9 s, express 1.7 s, kumi 1.2 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for rails, least for kumi. These wall times are therefore less favourable to rails than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, rails's median attempt would be about 1.9 s shorter on a quiet machine and kumi's about 0.6 s, of medians of 50 s and 34 s.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 15 attempts. With that many, two stacks have to differ by about 36 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **codex:gpt-6.2-sol**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
