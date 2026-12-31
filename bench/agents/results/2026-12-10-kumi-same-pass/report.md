# Agents on the same tasks, stack by stack

**Same-pass Codex subscription run (kumi vs express, core 12 tasks) after prompt diet (-29% prompt bytes)**

48 attempts: 12 tasks, 2 stacks (kumi, express), 2 models. First attempt started 2026-12-10T05:13:53Z, the last one 2026-12-10T06:08:25Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6-luna`, codex-cli 0.175.0: 24 of 24 cells have an attempt (complete)
- `codex:gpt-6.2-sol`, codex-cli 0.175.0: 24 of 24 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## In short

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="charts/overview-dark.svg">
  <img alt="All models at a glance: Kumi vs other stacks, per stack and model" src="charts/overview-light.svg" width="540">
</picture>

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
| codex:gpt-6-luna | express 12/12, kumi 12/12 | express 44 s, kumi 51 s | express $0.004, kumi $0.005 | express 0, kumi 0 |
| codex:gpt-6.2-sol | express 12/12, kumi 12/12 | kumi 40 s, express 44 s | express $0.058, kumi $0.063 | express 0, kumi 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| codex:gpt-6-luna | express | 12 of 12 | 100 % (76 %–100 %) | 44 s (44 s) | $0.004 ($0.004) | 2.2 s | 0.42 | 0 | 0 | 0 | $0.055 |
| codex:gpt-6-luna | kumi | 12 of 12 | 100 % (76 %–100 %) | 51 s (51 s) | $0.005 ($0.005) | 1.9 s | 0.83 | 0 | 0 | 0 | $0.071 |
| codex:gpt-6.2-sol | express | 12 of 12 | 100 % (76 %–100 %) | 44 s (44 s) | $0.058 ($0.058) | 1.9 s | 0.08 | 0 | 0 | 0 | $0.744 |
| codex:gpt-6.2-sol | kumi | 12 of 12 | 100 % (76 %–100 %) | 40 s (40 s) | $0.063 ($0.063) | 1.5 s | 0.25 | 0 | 0 | 0 | $0.753 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6-luna

| Task | Kind | Difficulty | kumi | express |
|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 |
| **all** |  |  | **12/12** | **12/12** |

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | kumi | express |
|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 |
| **all** |  |  | **12/12** | **12/12** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6-luna

| Task | kumi | express |
|---|---|---|
| accountant-role | 53 s, $0.005 | 40 s, $0.003 |
| copy-lines | 62 s, $0.007 | 49 s, $0.004 |
| create-invoice | 42 s, $0.004 | 36 s, $0.003 |
| customers-page | 45 s, $0.005 | 40 s, $0.004 |
| delete-line | 58 s, $0.007 | 41 s, $0.004 |
| draft-only-lines | 42 s, $0.005 | 42 s, $0.004 |
| due-dates | 113 s, $0.011 | 73 s, $0.007 |
| list-order-bug | 37 s, $0.005 | 28 s, $0.002 |
| list-pagination | 56 s, $0.006 | 46 s, $0.004 |
| payments | 115 s, $0.009 | 47 s, $0.005 |
| rename-lines-table | 49 s, $0.005 | 48 s, $0.006 |
| slow-list | 29 s, $0.004 | 110 s, $0.008 |

### codex:gpt-6.2-sol

| Task | kumi | express |
|---|---|---|
| accountant-role | 60 s, $0.077 | 53 s, $0.071 |
| copy-lines | 45 s, $0.049 | 45 s, $0.044 |
| create-invoice | 34 s, $0.079 | 36 s, $0.067 |
| customers-page | 36 s, $0.048 | 68 s, $0.051 |
| delete-line | 31 s, $0.036 | 34 s, $0.062 |
| draft-only-lines | 30 s, $0.042 | 29 s, $0.033 |
| due-dates | 47 s, $0.057 | 65 s, $0.082 |
| list-order-bug | 26 s, $0.044 | 23 s, $0.034 |
| list-pagination | 48 s, $0.090 | 44 s, $0.047 |
| payments | 52 s, $0.095 | 50 s, $0.055 |
| rename-lines-table | 23 s, $0.068 | 32 s, $0.063 |
| slow-list | 73 s, $0.068 | 2.9 min, $0.135 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| express | 24 | 0 | 0 | 0 | 0 % |
| kumi | 24 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6-luna

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express |
|---|---|---|
| behaviour | 2/2, 49 s, $0.005 | 2/2, 44 s, $0.004 |
| bug | 1/1, 37 s, $0.005 | 1/1, 28 s, $0.002 |
| cross-cutting | 1/1, 53 s, $0.005 | 1/1, 40 s, $0.003 |
| endpoint | 2/2, 50 s, $0.005 | 2/2, 39 s, $0.003 |
| page | 1/1, 45 s, $0.005 | 1/1, 40 s, $0.004 |
| performance | 1/1, 29 s, $0.004 | 1/1, 110 s, $0.008 |
| refactor | 1/1, 49 s, $0.005 | 1/1, 48 s, $0.006 |
| schema | 1/1, 113 s, $0.011 | 1/1, 73 s, $0.007 |
| trap | 2/2, 89 s, $0.008 | 2/2, 48 s, $0.004 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express |
|---|---|---|
| behaviour | 2/2, 39 s, $0.066 | 2/2, 36 s, $0.040 |
| bug | 1/1, 26 s, $0.044 | 1/1, 23 s, $0.034 |
| cross-cutting | 1/1, 60 s, $0.077 | 1/1, 53 s, $0.071 |
| endpoint | 2/2, 32 s, $0.057 | 2/2, 35 s, $0.064 |
| page | 1/1, 36 s, $0.048 | 1/1, 68 s, $0.051 |
| performance | 1/1, 73 s, $0.068 | 1/1, 2.9 min, $0.135 |
| refactor | 1/1, 23 s, $0.068 | 1/1, 32 s, $0.063 |
| schema | 1/1, 47 s, $0.057 | 1/1, 65 s, $0.082 |
| trap | 2/2, 49 s, $0.072 | 2/2, 48 s, $0.049 |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 2.5 and 62.4, median 9.5, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| express | 24 | 44 s | 2.0 s | 5 % | 2.0 s (1.7–35.0) | 571 MB | 10.3 |
| kumi | 24 | 46 s | 1.8 s | 4 % | 16.1 s (0.2–43.7) | 476 MB | 8.6 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 4 % and 5 % of the wall time. Per attempt, median: express 2.0 s, kumi 1.8 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for express, least for kumi. These wall times are therefore less favourable to express than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, express's median attempt would be about 1.0 s shorter on a quiet machine and kumi's about 0.9 s, of medians of 44 s and 46 s.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 12 attempts. With that many, two stacks have to differ by about 40 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **codex:gpt-6-luna**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **codex:gpt-6.2-sol**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **All models together** (24 attempts for the stack with the most): no two stacks can be ranked. This sum mixes models and tools of different strength and is not a rate anyone will meet in practice; it is here only because it is the largest sample the run has.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
