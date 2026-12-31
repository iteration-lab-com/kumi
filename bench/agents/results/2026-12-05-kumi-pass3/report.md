# Agents on the same tasks, stack by stack

**Kumi only, as the framework is on 2026-12-05, third pass: the same twelve tasks and five models as results/2026-12-03 and results/2026-12-04-kumi-short-guide, one attempt per model. Since the second pass: `kumi docs` answers with an index of small topics and one short entry per diagnostic code instead of sections of the complete guide, the short guide in the prompt was rewritten (15.4 KB), every checker diagnostic ends in a fix line, and the framework grew (components, uploads, nested input, replay). It cannot say which change did what, and the other four stacks were not run again.**

60 attempts: 12 tasks, 1 stacks (kumi), 5 models. First attempt started 2026-12-05T12:19:40Z, the last one 2026-12-05T13:40:39Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6-luna`, codex-cli 0.166.0: 12 of 12 cells have an attempt (complete)
- `claude:claude-haiku-5-5`, 2.1.325 (Claude Code): 12 of 12 cells have an attempt (complete)
- `claude:claude-sonnet-5-5`, 2.1.325 (Claude Code): 12 of 12 cells have an attempt (complete)
- `codex:gpt-6.2-sol`, codex-cli 0.166.0: 12 of 12 cells have an attempt (complete)
- `claude:claude-opus-5-5`, 2.1.325 (Claude Code): 12 of 12 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- `claude:claude-haiku-5-5`: the tool's own figure for the same 12 attempts adds up to $0.211; the price table gives $0.211 (the same).
- `claude:claude-sonnet-5-5`: the tool's own figure for the same 12 attempts adds up to $1.12; the price table gives $1.12 (the same).
- `claude:claude-opus-5-5`: the tool's own figure for the same 12 attempts adds up to $3.74; the price table gives $3.74 (the same).

A task is **solved** when every hidden check passes against the built and running app. **False green**: the stack's own checks and tests passed when the agent stopped, and the hidden checks did not: how far the stack's own checks can be trusted. **Stopped red**: the agent stopped while the project's own build, check or tests were failing.

## Beside the runs of 2026-12-03 and 2026-12-04-kumi-short-guide

The rows named after another run are from [2026-12-03](../2026-12-03/report.md) and [2026-12-04-kumi-short-guide](../2026-12-04-kumi-short-guide/report.md): other attempts, made at another time. **They are not a rerun.** What differs between the runs is in the note at the top of this report.
- The note of `2026-12-03`: "Every task on every stack, one model after another, on subscription logins; dollars are what the same tokens cost at API list prices. The machine was doing other work throughout: see the load per attempt."
- The note of `2026-12-04-kumi-short-guide`: "Kumi only, with two things changed since results/2026-12-03: the framework's short guide in the prompt instead of the complete one, and a checker that says more (an example may show a refused input, a seed is held to the invariants before the call, 401 and 403 have one name each, more fix lines). The same twelve tasks, one attempt per model; to be read beside the Kumi rows of that run. It cannot say which of the two changes did what."

**axum, express, hono, rails were not run again**: their rows are an earlier run's, on the tasks and models of this one. A difference between a row of this run and a row of an earlier one is a difference between two runs as well as between two stacks.

### codex:gpt-6-luna

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens | Attempts that asked the framework's `docs` command | What it printed, all attempts |
|---|---|---|---|---|---|---|---|---|
| kumi | 2026-12-03 | 22 of 24 | 59 s | $0.007 | 1.33 | 2 | – | – |
| kumi | 2026-12-04-kumi-short-guide | 12 of 12 | 56 s | $0.007 | 0.83 | 0 | – | – |
| kumi | this run | 12 of 12 | 64 s | $0.006 | 0.83 | 0 | 2 of 12 (2 calls) | 2.5 KB |
| axum | 2026-12-03 | 24 of 24 | 56 s | $0.005 | 0.62 | 0 | – | – |
| express | 2026-12-03 | 24 of 24 | 42 s | $0.004 | 0.42 | 0 | – | – |
| hono | 2026-12-03 | 24 of 24 | 47 s | $0.004 | 0.50 | 0 | – | – |
| rails | 2026-12-03 | 24 of 24 | 47 s | $0.004 | 0.62 | 0 | – | – |

### claude:claude-haiku-5-5

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens | Attempts that asked the framework's `docs` command | What it printed, all attempts |
|---|---|---|---|---|---|---|---|---|
| kumi | 2026-12-03 | 24 of 24 | 50 s | $0.016 | 0.71 | 0 | – | – |
| kumi | 2026-12-04-kumi-short-guide | 12 of 12 | 39 s | $0.011 | 0.50 | 0 | – | – |
| kumi | this run | 12 of 12 | 57 s | $0.017 | 0.33 | 0 | 4 of 12 (14 calls) | 19.0 KB |
| axum | 2026-12-03 | 24 of 24 | 44 s | $0.013 | 0.54 | 0 | – | – |
| express | 2026-12-03 | 24 of 24 | 30 s | $0.009 | 0.12 | 0 | – | – |
| hono | 2026-12-03 | 24 of 24 | 32 s | $0.010 | 0.21 | 0 | – | – |
| rails | 2026-12-03 | 23 of 24 | 38 s | $0.010 | 0.25 | 1 | – | – |

### claude:claude-sonnet-5-5

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens | Attempts that asked the framework's `docs` command | What it printed, all attempts |
|---|---|---|---|---|---|---|---|---|
| kumi | 2026-12-03 | 24 of 24 | 16 s | $0.138 | 0.58 | 0 | – | – |
| kumi | 2026-12-04-kumi-short-guide | 12 of 12 | 19 s | $0.087 | 0.33 | 0 | – | – |
| kumi | this run | 12 of 12 | 17 s | $0.089 | 0.58 | 0 | 2 of 12 (2 calls) | 2.5 KB |
| axum | 2026-12-03 | 24 of 24 | 23 s | $0.087 | 0.25 | 0 | – | – |
| express | 2026-12-03 | 24 of 24 | 16 s | $0.066 | 0.08 | 0 | – | – |
| hono | 2026-12-03 | 24 of 24 | 18 s | $0.076 | 0.33 | 0 | – | – |
| rails | 2026-12-03 | 24 of 24 | 19 s | $0.065 | 0.25 | 0 | – | – |

### codex:gpt-6.2-sol

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens | Attempts that asked the framework's `docs` command | What it printed, all attempts |
|---|---|---|---|---|---|---|---|---|
| kumi | 2026-12-03 | 16 of 16 | 63 s | $0.107 | 0.38 | 0 | – | – |
| kumi | 2026-12-04-kumi-short-guide | 12 of 12 | 69 s | $0.105 | 0.25 | 0 | – | – |
| kumi | this run | 12 of 12 | 64 s | $0.103 | 0.17 | 0 | 6 of 12 (10 calls) | 14.6 KB |
| axum | 2026-12-03 | 16 of 16 | 57 s | $0.071 | 0.12 | 0 | – | – |
| express | 2026-12-03 | 15 of 15 | 43 s | $0.067 | 0.20 | 0 | – | – |
| hono | 2026-12-03 | 15 of 15 | 44 s | $0.072 | 0.33 | 0 | – | – |
| rails | 2026-12-03 | 15 of 15 | 46 s | $0.074 | 0.07 | 0 | – | – |

### claude:claude-opus-5-5

| Stack | Run | Solved | Median time | Median cost | Failed check rounds per attempt | False greens | Attempts that asked the framework's `docs` command | What it printed, all attempts |
|---|---|---|---|---|---|---|---|---|
| kumi | 2026-12-03 | 12 of 12 | 45 s | $0.417 | 0.42 | 0 | – | – |
| kumi | 2026-12-04-kumi-short-guide | 12 of 12 | 43 s | $0.250 | 0.67 | 0 | – | – |
| kumi | this run | 12 of 12 | 46 s | $0.260 | 0.92 | 0 | 3 of 12 (10 calls) | 7.9 KB |
| axum | 2026-12-03 | 12 of 12 | 49 s | $0.329 | 0.83 | 0 | – | – |
| express | 2026-12-03 | 12 of 12 | 30 s | $0.193 | 0.08 | 0 | – | – |
| hono | 2026-12-03 | 12 of 12 | 29 s | $0.191 | 0.33 | 0 | – | – |
| rails | 2026-12-03 | 12 of 12 | 41 s | $0.236 | 0.17 | 0 | – | – |

A failed check round is a run of the project's own build, check or tests by the agent that failed (counted from the transcripts, the same way for every stack; see `bench_agents/rounds.py`).

The last two columns count, from the transcripts, the calls of a framework's own documentation command (`kumi docs ...`; the other four stacks have none) and the bytes they put into the agent's conversation. – : not counted for that run (its transcripts are not kept with the results, and the count was added later).

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| claude:claude-haiku-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 57 s (57 s) | $0.017 ($0.017) | 4.8 s | 0.33 | 0 | 0 | 0 | $0.211 |
| claude:claude-opus-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 46 s (46 s) | $0.260 ($0.260) | 3.9 s | 0.92 | 0 | 0 | 0 | $3.74 |
| claude:claude-sonnet-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 17 s (17 s) | $0.089 ($0.089) | 1.9 s | 0.58 | 0 | 0 | 0 | $1.12 |
| codex:gpt-6-luna | kumi | 12 of 12 | 100 % (76 %–100 %) | 64 s (64 s) | $0.006 ($0.006) | 2.1 s | 0.83 | 0 | 0 | 0 | $0.083 |
| codex:gpt-6.2-sol | kumi | 12 of 12 | 100 % (76 %–100 %) | 64 s (64 s) | $0.103 ($0.103) | 3.5 s | 0.17 | 0 | 0 | 0 | $1.25 |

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
| accountant-role | 72 s, $0.007 |
| copy-lines | 73 s, $0.008 |
| create-invoice | 57 s, $0.007 |
| customers-page | 51 s, $0.005 |
| delete-line | 66 s, $0.006 |
| draft-only-lines | 36 s, $0.003 |
| due-dates | 2.6 min, $0.019 |
| list-order-bug | 23 s, $0.002 |
| list-pagination | 62 s, $0.006 |
| payments | 83 s, $0.008 |
| rename-lines-table | 65 s, $0.006 |
| slow-list | 33 s, $0.005 |

### claude:claude-haiku-5-5

| Task | kumi |
|---|---|
| accountant-role | 111 s, $0.030 |
| copy-lines | 85 s, $0.025 |
| create-invoice | 41 s, $0.014 |
| customers-page | 37 s, $0.012 |
| delete-line | 26 s, $0.010 |
| draft-only-lines | 16 s, $0.006 |
| due-dates | 106 s, $0.030 |
| list-order-bug | 22 s, $0.007 |
| list-pagination | 52 s, $0.017 |
| payments | 63 s, $0.021 |
| rename-lines-table | 66 s, $0.023 |
| slow-list | 93 s, $0.016 |

### claude:claude-sonnet-5-5

| Task | kumi |
|---|---|
| accountant-role | 28 s, $0.140 |
| copy-lines | 22 s, $0.106 |
| create-invoice | 13 s, $0.083 |
| customers-page | 19 s, $0.099 |
| delete-line | 18 s, $0.095 |
| draft-only-lines | 12 s, $0.070 |
| due-dates | 31 s, $0.148 |
| list-order-bug | 12 s, $0.062 |
| list-pagination | 16 s, $0.074 |
| payments | 22 s, $0.100 |
| rename-lines-table | 11 s, $0.078 |
| slow-list | 13 s, $0.066 |

### codex:gpt-6.2-sol

| Task | kumi |
|---|---|
| accountant-role | 91 s, $0.126 |
| copy-lines | 93 s, $0.110 |
| create-invoice | 49 s, $0.093 |
| customers-page | 40 s, $0.054 |
| delete-line | 64 s, $0.101 |
| draft-only-lines | 34 s, $0.119 |
| due-dates | 72 s, $0.108 |
| list-order-bug | 27 s, $0.090 |
| list-pagination | 68 s, $0.088 |
| payments | 64 s, $0.098 |
| rename-lines-table | 59 s, $0.161 |
| slow-list | 82 s, $0.105 |

### claude:claude-opus-5-5

| Task | kumi |
|---|---|
| accountant-role | 54 s, $0.464 |
| copy-lines | 39 s, $0.242 |
| create-invoice | 44 s, $0.259 |
| customers-page | 30 s, $0.222 |
| delete-line | 35 s, $0.235 |
| draft-only-lines | 24 s, $0.191 |
| due-dates | 96 s, $0.553 |
| list-order-bug | 22 s, $0.158 |
| list-pagination | 76 s, $0.390 |
| payments | 81 s, $0.416 |
| rename-lines-table | 57 s, $0.345 |
| slow-list | 47 s, $0.260 |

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
| behaviour | 2/2, 49 s, $0.005 |
| bug | 1/1, 23 s, $0.002 |
| cross-cutting | 1/1, 72 s, $0.007 |
| endpoint | 2/2, 62 s, $0.006 |
| page | 1/1, 51 s, $0.005 |
| performance | 1/1, 33 s, $0.005 |
| refactor | 1/1, 65 s, $0.006 |
| schema | 1/1, 2.6 min, $0.019 |
| trap | 2/2, 78 s, $0.008 |

### claude:claude-haiku-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 34 s, $0.012 |
| bug | 1/1, 22 s, $0.007 |
| cross-cutting | 1/1, 111 s, $0.030 |
| endpoint | 2/2, 33 s, $0.012 |
| page | 1/1, 37 s, $0.012 |
| performance | 1/1, 93 s, $0.016 |
| refactor | 1/1, 66 s, $0.023 |
| schema | 1/1, 106 s, $0.030 |
| trap | 2/2, 74 s, $0.023 |

### claude:claude-sonnet-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 14 s, $0.072 |
| bug | 1/1, 12 s, $0.062 |
| cross-cutting | 1/1, 28 s, $0.140 |
| endpoint | 2/2, 16 s, $0.089 |
| page | 1/1, 19 s, $0.099 |
| performance | 1/1, 13 s, $0.066 |
| refactor | 1/1, 11 s, $0.078 |
| schema | 1/1, 31 s, $0.148 |
| trap | 2/2, 22 s, $0.103 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 51 s, $0.104 |
| bug | 1/1, 27 s, $0.090 |
| cross-cutting | 1/1, 91 s, $0.126 |
| endpoint | 2/2, 56 s, $0.097 |
| page | 1/1, 40 s, $0.054 |
| performance | 1/1, 82 s, $0.105 |
| refactor | 1/1, 59 s, $0.161 |
| schema | 1/1, 72 s, $0.108 |
| trap | 2/2, 79 s, $0.104 |

### claude:claude-opus-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi |
|---|---|
| behaviour | 2/2, 50 s, $0.291 |
| bug | 1/1, 22 s, $0.158 |
| cross-cutting | 1/1, 54 s, $0.464 |
| endpoint | 2/2, 40 s, $0.247 |
| page | 1/1, 30 s, $0.222 |
| performance | 1/1, 47 s, $0.260 |
| refactor | 1/1, 57 s, $0.345 |
| schema | 1/1, 96 s, $0.553 |
| trap | 2/2, 60 s, $0.329 |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.8 and 40.0, median 5.0, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 29.3 min in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| kumi | 60 | 48 s | 2.5 s | 5 % | 0.7 s (0.1–1.6) | 683 MB | 5.0 |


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
