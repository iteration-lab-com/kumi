# Agents on the same tasks, stack by stack

**Hard multi-feature tasks (credit-notes, bulk-send, customer-statement) across all 5 stacks on Grok subscription (grok:grok-4.7-build-fast).**

15 attempts: 3 tasks, 5 stacks (kumi, axum, express, hono, rails), 1 model. First attempt started 2026-12-06T18:48:38Z, the last one 2026-12-06T20:59:10Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 900 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `grok:grok-4.7-build-fast`, grok 1.0.104 (c886b8920efa) [stable]: 15 of 15 cells have an attempt (complete)

- The cost of 15 attempts is unknown (no price for the model, or the tool reported no tokens).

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
| grok:grok-4.7-build-fast | axum 3/3, kumi 3/3, express 3/3, hono 3/3, rails 3/3 | axum 7.3 min, express 7.6 min, hono 8.3 min, kumi 8.8 min, rails 12.0 min |  | axum 0, kumi 0, express 0, hono 0, rails 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| grok:grok-4.7-build-fast | axum | 3 of 3 | 100 % (44 %–100 %) | 7.3 min (7.3 min) | – (–) | 20.7 s | – | 0 | 0 | 0 | $0.000 (+3 unknown) |
| grok:grok-4.7-build-fast | kumi | 3 of 3 | 100 % (44 %–100 %) | 8.8 min (8.8 min) | – (–) | 20.9 s | – | 0 | 0 | 0 | $0.000 (+3 unknown) |
| grok:grok-4.7-build-fast | express | 3 of 3 | 100 % (44 %–100 %) | 7.6 min (7.6 min) | – (–) | 11.3 s | – | 0 | 0 | 0 | $0.000 (+3 unknown) |
| grok:grok-4.7-build-fast | hono | 3 of 3 | 100 % (44 %–100 %) | 8.3 min (8.3 min) | – (–) | 10.7 s | – | 0 | 0 | 0 | $0.000 (+3 unknown) |
| grok:grok-4.7-build-fast | rails | 3 of 3 | 100 % (44 %–100 %) | 12.0 min (12.0 min) | – (–) | 23.1 s | – | 0 | 0 | 1 error | $0.000 (+3 unknown) |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### grok:grok-4.7-build-fast

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| bulk-send | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| customer-statement | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| **all** |  |  | **3/3** | **3/3** | **3/3** | **3/3** | **3/3** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### grok:grok-4.7-build-fast

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| bulk-send | 10.9 min, – | 6.8 min, – | 7.6 min, – | 5.0 min, – | 12.4 min, – |
| credit-notes | 8.8 min, – | 11.6 min, – | 8.2 min, – | 10.9 min, – | 12.0 min, – |
| customer-statement | 6.8 min, – | 7.3 min, – | 6.2 min, – | 8.3 min, – | 11.8 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| axum | 3 | 0 | 0 | 0 | 0 % |
| kumi | 3 | 0 | 0 | 0 | 0 % |
| express | 3 | 0 | 0 | 0 | 0 % |
| hono | 3 | 0 | 0 | 0 | 0 % |
| rails | 3 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| multi-feature | 3/3, 8.8 min, – | 3/3, 7.3 min, – | 3/3, 7.6 min, – | 3/3, 8.3 min, – | 3/3, 12.0 min, – |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 4.2 and 31.4, median 13.4, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| axum | 3 | 7.3 min | 20.7 s | 5 % | 18.0 s (14.4–23.6) | 549 MB | 7.8 |
| kumi | 3 | 8.8 min | 20.9 s | 4 % | 19.5 s (17.3–41.4) | 317 MB | 26.3 |
| express | 3 | 7.6 min | 11.3 s | 2 % | 2.9 s (1.8–3.5) | 229 MB | 7.5 |
| hono | 3 | 8.3 min | 10.7 s | 2 % | 0.4 s (0.4–0.8) | 232 MB | 11.3 |
| rails | 3 | 12.0 min | 23.1 s | 3 % | 5.5 s (4.6–5.5) | 301 MB | 19.1 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 2 % and 5 % of the wall time. Per attempt, median: rails 23.1 s, kumi 20.9 s, axum 20.7 s, express 11.3 s, hono 10.7 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for rails, least for hono. These wall times are therefore less favourable to rails than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, rails's median attempt would be about 11.6 s shorter on a quiet machine and hono's about 5.3 s, of medians of 12.0 min and 8.3 min.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 3 attempts. With that many, two stacks have to differ by about 80 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **grok:grok-4.7-build-fast**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
