# Agents on the same tasks, stack by stack

**Core 12 tasks across all 5 stacks on Grok subscription (grok:grok-4.7-build-fast).**

60 attempts: 12 tasks, 5 stacks (kumi, axum, express, hono, rails), 1 model. First attempt started 2026-12-09T11:36:47Z, the last one 2026-12-09T16:37:08Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 600 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `grok:grok-4.7-build-fast`, grok 1.0.106 (f5c6f2a85b5a) [alpha]: 60 of 60 cells have an attempt (complete)

- The cost of 60 attempts is unknown (no price for the model, or the tool reported no tokens).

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
| grok:grok-4.7-build-fast | axum 12/12, kumi 12/12, express 12/12, hono 12/12, rails 12/12 | express 3.4 min, axum 3.9 min, hono 3.9 min, kumi 4.7 min, rails 5.8 min |  | axum 0, kumi 0, express 0, hono 0, rails 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| grok:grok-4.7-build-fast | axum | 12 of 12 | 100 % (76 %–100 %) | 3.9 min (3.9 min) | – (–) | 13.6 s | – | 0 | 0 | 0 | $0.000 (+12 unknown) |
| grok:grok-4.7-build-fast | kumi | 12 of 12 | 100 % (76 %–100 %) | 4.7 min (4.7 min) | – (–) | 13.1 s | – | 0 | 0 | 0 | $0.000 (+12 unknown) |
| grok:grok-4.7-build-fast | express | 12 of 12 | 100 % (76 %–100 %) | 3.4 min (3.4 min) | – (–) | 7.2 s | – | 0 | 0 | 0 | $0.000 (+12 unknown) |
| grok:grok-4.7-build-fast | hono | 12 of 12 | 100 % (76 %–100 %) | 3.9 min (3.9 min) | – (–) | 7.2 s | – | 0 | 0 | 1 error | $0.000 (+12 unknown) |
| grok:grok-4.7-build-fast | rails | 12 of 12 | 100 % (76 %–100 %) | 5.8 min (5.8 min) | – (–) | 14.8 s | – | 0 | 0 | 0 | $0.000 (+12 unknown) |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### grok:grok-4.7-build-fast

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| copy-lines | trap | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| create-invoice | endpoint | easy | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| customers-page | page | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| **all** |  |  | **12/12** | **12/12** | **12/12** | **12/12** | **12/12** |

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### grok:grok-4.7-build-fast

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| accountant-role | 4.3 min, – | 3.8 min, – | 3.3 min, – | 2.3 min, – | 4.0 min, – |
| copy-lines | 5.0 min, – | 2.9 min, – | 3.4 min, – | 5.5 min, – | 7.3 min, – |
| create-invoice | 4.7 min, – | 4.0 min, – | 3.0 min, – | 9.1 min, – | 6.1 min, – |
| customers-page | 5.0 min, – | 4.5 min, – | 2.8 min, – | 3.7 min, – | 7.1 min, – |
| delete-line | 3.7 min, – | 2.1 min, – | 93 s, – | 2.4 min, – | 4.7 min, – |
| draft-only-lines | 2.2 min, – | 3.5 min, – | 103 s, – | 115 s, – | 4.5 min, – |
| due-dates | 7.2 min, – | 7.2 min, – | 6.6 min, – | 5.4 min, – | 7.0 min, – |
| list-order-bug | 63 s, – | 47 s, – | 40 s, – | 39 s, – | 84 s, – |
| list-pagination | 4.6 min, – | 3.3 min, – | 4.3 min, – | 3.5 min, – | 3.8 min, – |
| payments | 7.6 min, – | 4.3 min, – | 4.0 min, – | 5.1 min, – | 7.2 min, – |
| rename-lines-table | 2.5 min, – | 5.0 min, – | 3.5 min, – | 4.8 min, – | 5.6 min, – |
| slow-list | 5.4 min, – | 4.4 min, – | 4.5 min, – | 4.1 min, – | 8.1 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| axum | 12 | 0 | 0 | 0 | 0 % |
| kumi | 12 | 0 | 0 | 0 | 0 % |
| express | 12 | 0 | 0 | 0 | 0 % |
| hono | 12 | 0 | 0 | 0 | 0 % |
| rails | 12 | 0 | 0 | 0 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| behaviour | 2/2, 3.4 min, – | 2/2, 3.4 min, – | 2/2, 3.0 min, – | 2/2, 2.7 min, – | 2/2, 4.2 min, – |
| bug | 1/1, 63 s, – | 1/1, 47 s, – | 1/1, 40 s, – | 1/1, 39 s, – | 1/1, 84 s, – |
| cross-cutting | 1/1, 4.3 min, – | 1/1, 3.8 min, – | 1/1, 3.3 min, – | 1/1, 2.3 min, – | 1/1, 4.0 min, – |
| endpoint | 2/2, 4.2 min, – | 2/2, 3.0 min, – | 2/2, 2.2 min, – | 2/2, 5.7 min, – | 2/2, 5.4 min, – |
| page | 1/1, 5.0 min, – | 1/1, 4.5 min, – | 1/1, 2.8 min, – | 1/1, 3.7 min, – | 1/1, 7.1 min, – |
| performance | 1/1, 5.4 min, – | 1/1, 4.4 min, – | 1/1, 4.5 min, – | 1/1, 4.1 min, – | 1/1, 8.1 min, – |
| refactor | 1/1, 2.5 min, – | 1/1, 5.0 min, – | 1/1, 3.5 min, – | 1/1, 4.8 min, – | 1/1, 5.6 min, – |
| schema | 1/1, 7.2 min, – | 1/1, 7.2 min, – | 1/1, 6.6 min, – | 1/1, 5.4 min, – | 1/1, 7.0 min, – |
| trap | 2/2, 6.3 min, – | 2/2, 3.6 min, – | 2/2, 3.7 min, – | 2/2, 5.3 min, – | 2/2, 7.3 min, – |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 1.7 and 56.3, median 25.6, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| axum | 12 | 3.9 min | 13.6 s | 6 % | 20.4 s (13.7–28.9) | 1050 MB | 28.5 |
| kumi | 12 | 4.7 min | 13.1 s | 5 % | 16.4 s (0.7–26.4) | 597 MB | 24.8 |
| express | 12 | 3.4 min | 7.2 s | 4 % | 2.5 s (1.9–3.6) | 746 MB | 29.9 |
| hono | 12 | 3.9 min | 7.2 s | 3 % | 0.6 s (0.5–1.0) | 723 MB | 22.2 |
| rails | 12 | 5.8 min | 14.8 s | 4 % | 5.0 s (3.4–13.1) | 820 MB | 22.3 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 3 % and 6 % of the wall time. Per attempt, median: rails 14.8 s, axum 13.6 s, kumi 13.1 s, express 7.2 s, hono 7.2 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for rails, least for hono. These wall times are therefore less favourable to rails than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, rails's median attempt would be about 7.4 s shorter on a quiet machine and hono's about 3.6 s, of medians of 5.8 min and 3.9 min.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

An attempt that met a provider's usage or rate limit (or could not sign in) is not an attempt at the task: it is not in any table above, its time and tokens are counted nowhere, and it was made again from the start. They are listed here so that nobody takes them for failures of a stack.

| When (UTC) | Model | Cell | Kind | Try | Time lost | What the tool said | Then |
|---|---|---|---|---|---|---|---|
| 2026-12-09T11:54:15Z | grok:grok-4.7-build-fast | create-invoice · axum | no answer | 1 | 16 s | no answer from the model: the tool ended in an error before any output | waited 300 s and tried again |
| 2026-12-09T14:53:57Z | grok:grok-4.7-build-fast | list-order-bug · express | harness |  | – | Fail: list-order-bug on express: ./build.sh fails on the starting state. A planted change must leave the project's own checks green: $ ./build.sh npm error code | went on with the next attempt |
| 2026-12-09T14:04:49Z | grok:grok-4.7-build-fast | draft-only-lines · express | limit |  | – | stderr: resource-exhausted: The model is currently at capacity due to high demand (15.5s, 0 diff); re-run cleanly | re-run in resume pass |
| 2026-12-09T14:32:00Z | grok:grok-4.7-build-fast | due-dates · express | harness |  | – | mid-run ~/.npm/_cacache wipe caused npm ci --offline ENOTCACHED (yocto-queue-0.1.0.tgz); re-warmed cache and re-run | re-run in resume pass |
| 2026-12-09T15:09:18Z | grok:grok-4.7-build-fast | list-pagination · express | harness |  | – | mid-run ~/.npm/_cacache wipe caused npm ci --offline ENOTCACHED (yocto-queue-0.1.0.tgz); re-warmed cache and re-run | re-run in resume pass |
| 2026-12-09T15:28:23Z | grok:grok-4.7-build-fast | rename-lines-table · express | harness |  | – | mid-run ~/.npm/_cacache wipe caused npm ci --offline ENOTCACHED (yocto-queue-0.1.0.tgz); re-warmed cache and re-run | re-run in resume pass |
| 2026-12-09T16:27:42Z | grok:grok-4.7-build-fast | slow-list · rails | harness |  | – | OSError: [Errno 28] No space left on device: 'bench/agents/results/2026-12-09-grok-core-12/attempts/slow-list_rails_grok_grok-4.7-build-fast_1/logs' | went on with the next attempt |

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 12 attempts. With that many, two stacks have to differ by about 40 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **grok:grok-4.7-build-fast**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
