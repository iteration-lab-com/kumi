# Agents on the same tasks, stack by stack

**Kumi v0.1.37 vs Express across Claude Sonnet 5.5, Gemini 4 Neon, and Grok 4.7 (idle host, same day, --login all).**

90 attempts: 15 tasks, 2 stacks (kumi, express), 3 models. First attempt started 2026-12-31T03:28:32Z, the last one 2026-12-31T06:34:23Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `claude:claude-sonnet-5-5`, 2.1.358 (Claude Code): 30 of 30 cells have an attempt (complete)
- `antigravity:gemini-4-neon`, 1.6.6: 30 of 30 cells have an attempt (complete)
- `grok:grok-4.7-build-fast`, grok 1.0.122 (6601fc1d2a9d) [alpha]: 30 of 30 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- `claude:claude-sonnet-5-5`: the tool's own figure for the same 30 attempts adds up to $2.57; the price table gives $2.57 (the same).
- The cost of 60 attempts is unknown (no price for the model, or the tool reported no tokens).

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
| claude:claude-sonnet-5-5 | express 15/15, kumi 15/15 | express 16 s, kumi 16 s | express $0.071, kumi $0.085 | express 0, kumi 0 |
| antigravity:gemini-4-neon | express 15/15, kumi 15/15 | express 92 s, kumi 98 s |  | express 0, kumi 0 |
| grok:grok-4.7-build-fast | express 15/15, kumi 15/15 | express 4.1 min, kumi 4.6 min |  | express 0, kumi 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| antigravity:gemini-4-neon | express | 15 of 15 | 100 % (80 %–100 %) | 92 s (92 s) | – (–) | 3.3 s | 0.00 | 0 | 0 | 0 | $0.000 (+15 unknown) |
| antigravity:gemini-4-neon | kumi | 15 of 15 | 100 % (80 %–100 %) | 98 s (98 s) | – (–) | 2.2 s | 0.20 | 0 | 0 | 0 | $0.000 (+15 unknown) |
| claude:claude-sonnet-5-5 | express | 15 of 15 | 100 % (80 %–100 %) | 16 s (16 s) | $0.071 ($0.071) | 1.5 s | 0.07 | 0 | 0 | 0 | $1.16 |
| claude:claude-sonnet-5-5 | kumi | 15 of 15 | 100 % (80 %–100 %) | 16 s (16 s) | $0.085 ($0.085) | 0.8 s | 0.07 | 0 | 0 | 0 | $1.41 |
| grok:grok-4.7-build-fast | express | 15 of 15 | 100 % (80 %–100 %) | 4.1 min (4.1 min) | – (–) | 6.6 s | 0.00 | 0 | 0 | 0 | $0.000 (+15 unknown) |
| grok:grok-4.7-build-fast | kumi | 15 of 15 | 100 % (80 %–100 %) | 4.6 min (4.6 min) | – (–) | 10.6 s | 0.00 | 0 | 0 | 0 | $0.000 (+15 unknown) |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### claude:claude-sonnet-5-5

| Task | Kind | Difficulty | kumi | express |
|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 |
| bulk-send | multi-feature | hard | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 |
| customer-statement | multi-feature | hard | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 |
| **all** |  |  | **15/15** | **15/15** |

### antigravity:gemini-4-neon

| Task | Kind | Difficulty | kumi | express |
|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 |
| bulk-send | multi-feature | hard | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 |
| customer-statement | multi-feature | hard | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 |
| **all** |  |  | **15/15** | **15/15** |

### grok:grok-4.7-build-fast

| Task | Kind | Difficulty | kumi | express |
|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 |
| bulk-send | multi-feature | hard | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 |
| customer-statement | multi-feature | hard | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 |
| **all** |  |  | **15/15** | **15/15** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### claude:claude-sonnet-5-5

| Task | kumi | express |
|---|---|---|
| accountant-role | 19 s, $0.107 | 20 s, $0.080 |
| bulk-send | 25 s, $0.128 | 26 s, $0.099 |
| copy-lines | 17 s, $0.097 | 19 s, $0.082 |
| create-invoice | 14 s, $0.085 | 16 s, $0.068 |
| credit-notes | 29 s, $0.136 | 22 s, $0.092 |
| customer-statement | 24 s, $0.120 | 27 s, $0.112 |
| customers-page | 16 s, $0.082 | 19 s, $0.086 |
| delete-line | 11 s, $0.083 | 11 s, $0.056 |
| draft-only-lines | 10 s, $0.059 | 15 s, $0.063 |
| due-dates | 22 s, $0.121 | 30 s, $0.113 |
| list-order-bug | 8 s, $0.051 | 9 s, $0.047 |
| list-pagination | 12 s, $0.061 | 15 s, $0.069 |
| payments | 20 s, $0.115 | 16 s, $0.071 |
| rename-lines-table | 11 s, $0.084 | 13 s, $0.059 |
| slow-list | 11 s, $0.079 | 13 s, $0.061 |

### antigravity:gemini-4-neon

| Task | kumi | express |
|---|---|---|
| accountant-role | 98 s, – | 92 s, – |
| bulk-send | 104 s, – | 105 s, – |
| copy-lines | 2.2 min, – | 92 s, – |
| create-invoice | 78 s, – | 84 s, – |
| credit-notes | 2.2 min, – | 2.2 min, – |
| customer-statement | 2.1 min, – | 2.5 min, – |
| customers-page | 78 s, – | 70 s, – |
| delete-line | 74 s, – | 63 s, – |
| draft-only-lines | 47 s, – | 90 s, – |
| due-dates | 2.6 min, – | 2.7 min, – |
| list-order-bug | 48 s, – | 36 s, – |
| list-pagination | 86 s, – | 103 s, – |
| payments | 118 s, – | 107 s, – |
| rename-lines-table | 57 s, – | 82 s, – |
| slow-list | 3.0 min, – | 3.4 min, – |

### grok:grok-4.7-build-fast

| Task | kumi | express |
|---|---|---|
| accountant-role | 3.3 min, – | 88 s, – |
| bulk-send | 3.6 min, – | 4.5 min, – |
| copy-lines | 4.1 min, – | 4.7 min, – |
| create-invoice | 4.6 min, – | 3.6 min, – |
| credit-notes | 8.1 min, – | 5.9 min, – |
| customer-statement | 8.0 min, – | 3.7 min, – |
| customers-page | 3.1 min, – | 2.2 min, – |
| delete-line | 6.6 min, – | 3.6 min, – |
| draft-only-lines | 2.0 min, – | 116 s, – |
| due-dates | 5.8 min, – | 4.1 min, – |
| list-order-bug | 38 s, – | 26 s, – |
| list-pagination | 5.0 min, – | 6.4 min, – |
| payments | 6.1 min, – | 4.4 min, – |
| rename-lines-table | 2.8 min, – | 5.4 min, – |
| slow-list | 6.6 min, – | 4.4 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| express | 45 | 0 | 0 | 0 | 0 % |
| kumi | 45 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### claude:claude-sonnet-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express |
|---|---|---|
| behaviour | 2/2, 11 s, $0.060 | 2/2, 15 s, $0.066 |
| bug | 1/1, 8 s, $0.051 | 1/1, 9 s, $0.047 |
| cross-cutting | 1/1, 19 s, $0.107 | 1/1, 20 s, $0.080 |
| endpoint | 2/2, 12 s, $0.084 | 2/2, 13 s, $0.062 |
| multi-feature | 3/3, 25 s, $0.128 | 3/3, 26 s, $0.099 |
| page | 1/1, 16 s, $0.082 | 1/1, 19 s, $0.086 |
| performance | 1/1, 11 s, $0.079 | 1/1, 13 s, $0.061 |
| refactor | 1/1, 11 s, $0.084 | 1/1, 13 s, $0.059 |
| schema | 1/1, 22 s, $0.121 | 1/1, 30 s, $0.113 |
| trap | 2/2, 19 s, $0.106 | 2/2, 17 s, $0.077 |

### antigravity:gemini-4-neon

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express |
|---|---|---|
| behaviour | 2/2, 67 s, – | 2/2, 97 s, – |
| bug | 1/1, 48 s, – | 1/1, 36 s, – |
| cross-cutting | 1/1, 98 s, – | 1/1, 92 s, – |
| endpoint | 2/2, 76 s, – | 2/2, 74 s, – |
| multi-feature | 3/3, 2.1 min, – | 3/3, 2.2 min, – |
| page | 1/1, 78 s, – | 1/1, 70 s, – |
| performance | 1/1, 3.0 min, – | 1/1, 3.4 min, – |
| refactor | 1/1, 57 s, – | 1/1, 82 s, – |
| schema | 1/1, 2.6 min, – | 1/1, 2.7 min, – |
| trap | 2/2, 2.1 min, – | 2/2, 99 s, – |

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express |
|---|---|---|
| behaviour | 2/2, 3.5 min, – | 2/2, 4.2 min, – |
| bug | 1/1, 38 s, – | 1/1, 26 s, – |
| cross-cutting | 1/1, 3.3 min, – | 1/1, 88 s, – |
| endpoint | 2/2, 5.6 min, – | 2/2, 3.6 min, – |
| multi-feature | 3/3, 8.0 min, – | 3/3, 4.5 min, – |
| page | 1/1, 3.1 min, – | 1/1, 2.2 min, – |
| performance | 1/1, 6.6 min, – | 1/1, 4.4 min, – |
| refactor | 1/1, 2.8 min, – | 1/1, 5.4 min, – |
| schema | 1/1, 5.8 min, – | 1/1, 4.1 min, – |
| trap | 2/2, 5.1 min, – | 2/2, 4.6 min, – |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.0 and 2.7, median 0.4, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| express | 45 | 90 s | 3.3 s | 4 % | 1.7 s (1.7–1.8) | 1791 MB | 0.4 |
| kumi | 45 | 86 s | 2.2 s | 3 % | 0.9 s (0.1–1.2) | 2737 MB | 0.4 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 3 % and 4 % of the wall time. Per attempt, median: express 3.3 s, kumi 2.2 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for express, least for kumi. These wall times are therefore less favourable to express than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, express's median attempt would be about 1.6 s shorter on a quiet machine and kumi's about 1.1 s, of medians of 90 s and 86 s.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 15 attempts. With that many, two stacks have to differ by about 36 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **claude:claude-sonnet-5-5**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **antigravity:gemini-4-neon**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **grok:grok-4.7-build-fast**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **All models together** (45 attempts for the stack with the most): no two stacks can be ranked. This sum mixes models and tools of different strength and is not a rate anyone will meet in practice; it is here only because it is the largest sample the run has.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
