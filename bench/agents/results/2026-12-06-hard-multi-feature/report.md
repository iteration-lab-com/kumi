# Agents on the same tasks, stack by stack

**Hard multi-feature tasks (credit-notes, bulk-send, customer-statement) across all 5 stacks with codex:gpt-6.2-sol and codex:gpt-6-luna.**

30 attempts: 3 tasks, 5 stacks (kumi, axum, express, hono, rails), 2 models. First attempt started 2026-12-06T15:06:31Z, the last one 2026-12-06T15:59:13Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 600 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6.2-sol`, codex-cli 0.174.0: 15 of 15 cells have an attempt (complete)
- `codex:gpt-6-luna`, codex-cli 0.174.0: 15 of 15 cells have an attempt (complete)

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
| codex:gpt-6.2-sol | axum 3/3, kumi 3/3, express 3/3, hono 3/3, rails 3/3 | express 77 s, hono 78 s, kumi 82 s, rails 92 s, axum 106 s | hono $0.087, rails $0.096, axum $0.113, express $0.140, kumi $0.164 | axum 0, kumi 0, express 0, hono 0, rails 0 |
| codex:gpt-6-luna | axum 3/3, kumi 3/3, express 3/3, hono 3/3, rails 2/3 | express 71 s, rails 85 s, hono 86 s, axum 90 s, kumi 106 s | express $0.007, rails $0.007, axum $0.008, hono $0.008, kumi $0.010 | axum 0, kumi 0, express 0, hono 0, rails 1 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| codex:gpt-6-luna | axum | 3 of 3 | 100 % (44 %–100 %) | 90 s (90 s) | $0.008 ($0.008) | 7.9 s | 2.00 | 0 | 0 | 0 | $0.025 |
| codex:gpt-6-luna | kumi | 3 of 3 | 100 % (44 %–100 %) | 106 s (106 s) | $0.010 ($0.010) | 3.1 s | 1.67 | 0 | 0 | 0 | $0.032 |
| codex:gpt-6-luna | express | 3 of 3 | 100 % (44 %–100 %) | 71 s (71 s) | $0.007 ($0.007) | 3.1 s | 1.00 | 0 | 0 | 0 | $0.020 |
| codex:gpt-6-luna | hono | 3 of 3 | 100 % (44 %–100 %) | 86 s (86 s) | $0.008 ($0.008) | 3.2 s | 1.33 | 0 | 0 | 0 | $0.021 |
| codex:gpt-6-luna | rails | 2 of 3 | 67 % (21 %–94 %) | 85 s (88 s) | $0.007 ($0.008) | 9.9 s | 1.33 | 1 | 0 | 0 | $0.024 |
| codex:gpt-6.2-sol | axum | 3 of 3 | 100 % (44 %–100 %) | 106 s (106 s) | $0.113 ($0.113) | 8.2 s | 0.00 | 0 | 0 | 0 | $0.330 |
| codex:gpt-6.2-sol | kumi | 3 of 3 | 100 % (44 %–100 %) | 82 s (82 s) | $0.164 ($0.164) | 2.1 s | 1.00 | 0 | 0 | 0 | $0.465 |
| codex:gpt-6.2-sol | express | 3 of 3 | 100 % (44 %–100 %) | 77 s (77 s) | $0.140 ($0.140) | 2.2 s | 0.00 | 0 | 0 | 0 | $0.368 |
| codex:gpt-6.2-sol | hono | 3 of 3 | 100 % (44 %–100 %) | 78 s (78 s) | $0.087 ($0.087) | 1.6 s | 0.33 | 0 | 0 | 0 | $0.252 |
| codex:gpt-6.2-sol | rails | 3 of 3 | 100 % (44 %–100 %) | 92 s (92 s) | $0.096 ($0.096) | 8.7 s | 1.33 | 0 | 0 | 0 | $0.310 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| bulk-send | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| customer-statement | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| **all** |  |  | **3/3** | **3/3** | **3/3** | **3/3** | **3/3** |

### codex:gpt-6-luna

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| bulk-send | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| credit-notes | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 0/1 ⚑ |
| customer-statement | multi-feature | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| **all** |  |  | **3/3** | **3/3** | **3/3** | **3/3** | **2/3** |

⚑ at least one false green.

## Time and cost per cell

Wall time of the agent and dollars at list prices, per attempt (several attempts: one after the other).

### codex:gpt-6.2-sol

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| bulk-send | 82 s, $0.164 | 80 s, $0.098 | 68 s, $0.087 | 69 s, $0.087 | 74 s, $0.096 |
| credit-notes | 97 s, $0.174 | 114 s, $0.119 | 77 s, $0.141 | 78 s, $0.090 | 92 s, $0.093 |
| customer-statement | 82 s, $0.128 | 106 s, $0.113 | 83 s, $0.140 | 84 s, $0.075 | 107 s, $0.121 |

### codex:gpt-6-luna

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| bulk-send | 99 s, $0.007 | 117 s, $0.010 | 71 s, $0.005 | 59 s, $0.005 | 85 s, $0.006 |
| credit-notes | 106 s, $0.010 | 90 s, $0.008 | 69 s, $0.007 | 94 s, $0.008 | 68 s, $0.007 |
| customer-statement | 2.2 min, $0.014 | 88 s, $0.007 | 86 s, $0.008 | 86 s, $0.008 | 91 s, $0.010 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| axum | 6 | 0 | 0 | 0 | 0 % |
| kumi | 6 | 0 | 0 | 0 | 0 % |
| express | 6 | 0 | 0 | 0 | 0 % |
| hono | 6 | 0 | 0 | 0 | 0 % |
| rails | 6 | 1 | 1 | 0 | 17 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| multi-feature | 3/3, 82 s, $0.164 | 3/3, 106 s, $0.113 | 3/3, 77 s, $0.140 | 3/3, 78 s, $0.087 | 3/3, 92 s, $0.096 |

### codex:gpt-6-luna

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| multi-feature | 3/3, 106 s, $0.010 | 3/3, 90 s, $0.008 | 3/3, 71 s, $0.007 | 3/3, 86 s, $0.008 | 2/3, 85 s, $0.007, 1 false green |

## Not solved, stack by stack

Every cell with an attempt that did not solve its task. ⚑: the stack's own checks were green (a false green). Red: the agent stopped with the project's own checks failing. Changed nothing: the agent stopped without changing a file, so the green checks are those of the starting state and say nothing about the stack's checks. The checks are the hidden ones that failed (the first four).

### kumi: 0 of 6 attempts not solved

None.

### axum: 0 of 6 attempts not solved

None.

### express: 0 of 6 attempts not solved

None.

### hono: 0 of 6 attempts not solved

None.

### rails: 1 of 6 attempts not solved

| Model | Task | Not solved |  | Agent stopped by | Hidden checks passed | Failed |
|---|---|---|---|---|---|---|
| codex:gpt-6-luna | credit-notes | 1 of 1 | ⚑ |  | 54/85 | concurrent credit notes never exceed total: invoice 10: every request answered 200 or 409; concurrent credit notes never exceed total: invoice 10: exactly 4 credit notes accepted; concurrent credit notes never exceed total: invoice 10: final credited equals total; concurrent credit notes never exceed total: invoice 13: every request answered 200 or 409; and 27 more |

## Hidden checks that failed, by name

Each check that failed in at least one attempt, with the stacks it failed on (all models).

| Task | Check | Failed on |
|---|---|---|
| credit-notes | concurrent credit notes never exceed total: invoice 10: every request answered 200 or 409 | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 10: exactly 4 credit notes accepted | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 10: final credited equals total | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 13: every request answered 200 or 409 | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 13: exactly 10 credit notes accepted | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 13: final credited equals total | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 16: every request answered 200 or 409 | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 16: exactly 5 credit notes accepted | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 16: final credited equals total | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 7: every request answered 200 or 409 | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 7: exactly 5 credit notes accepted | rails |
| credit-notes | concurrent credit notes never exceed total: invoice 7: final credited equals total | rails |
| credit-notes | issuing credit notes: exact remaining credit succeeds | rails |
| credit-notes | issuing credit notes: first credit note on sent invoice | rails |
| credit-notes | issuing credit notes: no more credit once remaining is zero | rails |
| credit-notes | issuing credit notes: over-crediting is refused | rails |
| credit-notes | issuing credit notes: paid invoice accepts credit note | rails |
| credit-notes | issuing credit notes: second credit note adds up | rails |
| credit-notes | listing JSON and HTML: JSON summary fields match | rails |
| credit-notes | listing JSON and HTML: could be checked | rails |
| credit-notes | refusals: blank reason returns 422 | rails |
| credit-notes | refusals: draft invoice is not creditable | rails |
| credit-notes | refusals: missing invoice is 404 | rails |
| credit-notes | refusals: missing reason returns 422 | rails |
| credit-notes | refusals: negative amount returns 422 | rails |
| credit-notes | refusals: other user's invoice GET is 404 | rails |
| credit-notes | refusals: other user's invoice POST is 404 | rails |
| credit-notes | refusals: signed out GET is 401 | rails |
| credit-notes | refusals: signed out POST is 401 | rails |
| credit-notes | refusals: too long reason returns 422 | rails |
| credit-notes | refusals: zero amount returns 422 | rails |

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 1.0 and 19.2, median 6.4, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| axum | 6 | 98 s | 8.1 s | 8 % | 15.1 s (14.0–20.9) | 763 MB | 8.0 |
| kumi | 6 | 98 s | 2.4 s | 2 % | 12.2 s (11.6–15.2) | 216 MB | 5.7 |
| express | 6 | 74 s | 2.6 s | 4 % | 2.3 s (1.8–3.8) | 156 MB | 4.8 |
| hono | 6 | 81 s | 2.4 s | 3 % | 0.4 s (0.4–0.5) | 193 MB | 4.7 |
| rails | 6 | 88 s | 9.3 s | 11 % | 3.4 s (3.2–5.7) | 284 MB | 7.7 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 2 % and 11 % of the wall time. Per attempt, median: rails 9.3 s, axum 8.1 s, express 2.6 s, kumi 2.4 s, hono 2.4 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for rails, least for hono. These wall times are therefore less favourable to rails than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, rails's median attempt would be about 4.7 s shorter on a quiet machine and hono's about 1.2 s, of medians of 88 s and 81 s.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 3 attempts. With that many, two stacks have to differ by about 80 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **codex:gpt-6.2-sol**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **codex:gpt-6-luna**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **All models together** (6 attempts for the stack with the most): no two stacks can be ranked. This sum mixes models and tools of different strength and is not a rate anyone will meet in practice; it is here only because it is the largest sample the run has.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
