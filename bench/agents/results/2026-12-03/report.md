# Agents on the same tasks, stack by stack

**Every task on every stack, one model after another, on subscription logins; dollars are what the same tokens cost at API list prices. The machine was doing other work throughout: see the load per attempt.**

497 attempts: 12 tasks, 5 stacks (kumi, axum, express, hono, rails), 5 models. First attempt started 2026-12-03T17:28:26Z, the last one 2026-12-04T02:17:35Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `codex:gpt-6-luna`, codex-cli 0.166.0: 60 of 60 cells have an attempt (complete); 120 attempts in all
- `claude:claude-haiku-5-5`, 2.1.325 (Claude Code): 60 of 60 cells have an attempt (complete); 120 attempts in all
- `claude:claude-sonnet-5-5`, 2.1.325 (Claude Code): 60 of 60 cells have an attempt (complete); 120 attempts in all
- `codex:gpt-6.2-sol`, codex-cli 0.166.0: 60 of 60 cells have an attempt (complete); 77 attempts in all
- `claude:claude-opus-5-5`, 2.1.325 (Claude Code): 60 of 60 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- `claude:claude-haiku-5-5`: the tool's own figure for the same 120 attempts adds up to $1.67; the price table gives $1.67 (the same).
- `claude:claude-sonnet-5-5`: the tool's own figure for the same 120 attempts adds up to $11.03; the price table gives $11.03 (the same).
- `claude:claude-opus-5-5`: the tool's own figure for the same 60 attempts adds up to $17.46; the price table gives $17.46 (the same).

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
| codex:gpt-6-luna | axum 24/24, express 24/24, hono 24/24, rails 24/24, kumi 22/24 | express 42 s, hono 47 s, rails 47 s, axum 56 s, kumi 59 s | express $0.004, hono $0.004, rails $0.004, axum $0.005, kumi $0.007 | axum 0, express 0, hono 0, rails 0, kumi 2 |
| claude:claude-haiku-5-5 | axum 24/24, kumi 24/24, express 24/24, hono 24/24, rails 23/24 | express 30 s, hono 32 s, rails 38 s, axum 44 s, kumi 50 s | express $0.009, rails $0.010, hono $0.010, axum $0.013, kumi $0.016 | axum 0, kumi 0, express 0, hono 0, rails 1 |
| claude:claude-sonnet-5-5 | axum 24/24, kumi 24/24, express 24/24, hono 24/24, rails 24/24 | kumi 16 s, express 16 s, hono 18 s, rails 19 s, axum 23 s | rails $0.065, express $0.066, hono $0.076, axum $0.087, kumi $0.138 | axum 0, kumi 0, express 0, hono 0, rails 0 |
| codex:gpt-6.2-sol (unequal numbers of attempts: incomplete) | axum 16/16, kumi 16/16, express 15/15, hono 15/15, rails 15/15 | express 43 s, hono 44 s, rails 46 s, axum 57 s, kumi 63 s | express $0.067, axum $0.071, hono $0.072, rails $0.074, kumi $0.107 | axum 0, kumi 0, express 0, hono 0, rails 0 |
| claude:claude-opus-5-5 | axum 12/12, kumi 12/12, express 12/12, hono 12/12, rails 12/12 | hono 29 s, express 30 s, rails 41 s, kumi 45 s, axum 49 s | hono $0.191, express $0.193, rails $0.236, axum $0.329, kumi $0.417 | axum 0, kumi 0, express 0, hono 0, rails 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| claude:claude-haiku-5-5 | axum | 24 of 24 | 100 % (86 %–100 %) | 44 s (44 s) | $0.013 ($0.013) | 6.7 s | 0.54 | 0 | 0 | 0 | $0.363 |
| claude:claude-haiku-5-5 | kumi | 24 of 24 | 100 % (86 %–100 %) | 50 s (50 s) | $0.016 ($0.016) | 3.6 s | 0.71 | 0 | 0 | 0 | $0.443 |
| claude:claude-haiku-5-5 | express | 24 of 24 | 100 % (86 %–100 %) | 30 s (30 s) | $0.009 ($0.009) | 3.3 s | 0.12 | 0 | 0 | 0 | $0.260 |
| claude:claude-haiku-5-5 | hono | 24 of 24 | 100 % (86 %–100 %) | 32 s (32 s) | $0.010 ($0.010) | 2.5 s | 0.21 | 0 | 0 | 0 | $0.292 |
| claude:claude-haiku-5-5 | rails | 23 of 24 | 96 % (80 %–99 %) | 38 s (37 s) | $0.010 ($0.009) | 5.8 s | 0.25 | 1 | 0 | 0 | $0.315 |
| claude:claude-opus-5-5 | axum | 12 of 12 | 100 % (76 %–100 %) | 49 s (49 s) | $0.329 ($0.329) | 6.2 s | 0.83 | 0 | 0 | 0 | $3.95 |
| claude:claude-opus-5-5 | kumi | 12 of 12 | 100 % (76 %–100 %) | 45 s (45 s) | $0.417 ($0.417) | 3.5 s | 0.42 | 0 | 0 | 0 | $5.06 |
| claude:claude-opus-5-5 | express | 12 of 12 | 100 % (76 %–100 %) | 30 s (30 s) | $0.193 ($0.193) | 2.1 s | 0.08 | 0 | 0 | 0 | $2.50 |
| claude:claude-opus-5-5 | hono | 12 of 12 | 100 % (76 %–100 %) | 29 s (29 s) | $0.191 ($0.191) | 1.8 s | 0.33 | 0 | 0 | 0 | $2.62 |
| claude:claude-opus-5-5 | rails | 12 of 12 | 100 % (76 %–100 %) | 41 s (41 s) | $0.236 ($0.236) | 3.8 s | 0.17 | 0 | 0 | 0 | $3.33 |
| claude:claude-sonnet-5-5 | axum | 24 of 24 | 100 % (86 %–100 %) | 23 s (23 s) | $0.087 ($0.087) | 5.2 s | 0.25 | 0 | 0 | 0 | $2.31 |
| claude:claude-sonnet-5-5 | kumi | 24 of 24 | 100 % (86 %–100 %) | 16 s (16 s) | $0.138 ($0.138) | 1.8 s | 0.58 | 0 | 0 | 0 | $3.58 |
| claude:claude-sonnet-5-5 | express | 24 of 24 | 100 % (86 %–100 %) | 16 s (16 s) | $0.066 ($0.066) | 2.0 s | 0.08 | 0 | 0 | 0 | $1.71 |
| claude:claude-sonnet-5-5 | hono | 24 of 24 | 100 % (86 %–100 %) | 18 s (18 s) | $0.076 ($0.076) | 1.7 s | 0.33 | 0 | 0 | 0 | $1.82 |
| claude:claude-sonnet-5-5 | rails | 24 of 24 | 100 % (86 %–100 %) | 19 s (19 s) | $0.065 ($0.065) | 3.3 s | 0.25 | 0 | 0 | 0 | $1.60 |
| codex:gpt-6-luna | axum | 24 of 24 | 100 % (86 %–100 %) | 56 s (56 s) | $0.005 ($0.005) | 5.3 s | 0.62 | 0 | 0 | 0 | $0.136 |
| codex:gpt-6-luna | kumi | 22 of 24 | 92 % (74 %–98 %) | 59 s (59 s) | $0.007 ($0.007) | 2.3 s | 1.33 | 2 | 0 | 0 | $0.177 |
| codex:gpt-6-luna | express | 24 of 24 | 100 % (86 %–100 %) | 42 s (42 s) | $0.004 ($0.004) | 1.7 s | 0.42 | 0 | 0 | 0 | $0.096 |
| codex:gpt-6-luna | hono | 24 of 24 | 100 % (86 %–100 %) | 47 s (47 s) | $0.004 ($0.004) | 1.6 s | 0.50 | 0 | 0 | 0 | $0.118 |
| codex:gpt-6-luna | rails | 24 of 24 | 100 % (86 %–100 %) | 47 s (47 s) | $0.004 ($0.004) | 4.6 s | 0.62 | 0 | 0 | 0 | $0.113 |
| codex:gpt-6.2-sol | axum | 16 of 16 | 100 % (81 %–100 %) | 57 s (57 s) | $0.071 ($0.071) | 5.3 s | 0.12 | 0 | 0 | 0 | $1.17 |
| codex:gpt-6.2-sol | kumi | 16 of 16 | 100 % (81 %–100 %) | 63 s (63 s) | $0.107 ($0.107) | 3.2 s | 0.38 | 0 | 0 | 0 | $1.62 |
| codex:gpt-6.2-sol | express | 15 of 15 | 100 % (80 %–100 %) | 43 s (43 s) | $0.067 ($0.067) | 1.6 s | 0.20 | 0 | 0 | 0 | $1.05 |
| codex:gpt-6.2-sol | hono | 15 of 15 | 100 % (80 %–100 %) | 44 s (44 s) | $0.072 ($0.072) | 1.5 s | 0.33 | 0 | 0 | 0 | $1.04 |
| codex:gpt-6.2-sol | rails | 15 of 15 | 100 % (80 %–100 %) | 46 s (46 s) | $0.074 ($0.074) | 3.7 s | 0.07 | 0 | 0 | 0 | $1.12 |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### codex:gpt-6-luna

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 1/2 ⚑ | 2/2 | 2/2 | 2/2 | 2/2 |
| copy-lines | trap | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| create-invoice | endpoint | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| customers-page | page | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| delete-line | endpoint | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| draft-only-lines | behaviour | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| due-dates | schema | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| list-order-bug | bug | easy | 1/2 ⚑ | 2/2 | 2/2 | 2/2 | 2/2 |
| list-pagination | behaviour | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| payments | trap | hard | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| rename-lines-table | refactor | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| slow-list | performance | hard | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| **all** |  |  | **22/24** | **24/24** | **24/24** | **24/24** | **24/24** |

⚑ at least one false green.

### claude:claude-haiku-5-5

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| copy-lines | trap | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| create-invoice | endpoint | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| customers-page | page | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| delete-line | endpoint | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| draft-only-lines | behaviour | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| due-dates | schema | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| list-order-bug | bug | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| list-pagination | behaviour | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| payments | trap | hard | 2/2 | 2/2 | 2/2 | 2/2 | 1/2 ⚑ |
| rename-lines-table | refactor | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| slow-list | performance | hard | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| **all** |  |  | **24/24** | **24/24** | **24/24** | **24/24** | **23/24** |

⚑ at least one false green.

### claude:claude-sonnet-5-5

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| copy-lines | trap | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| create-invoice | endpoint | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| customers-page | page | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| delete-line | endpoint | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| draft-only-lines | behaviour | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| due-dates | schema | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| list-order-bug | bug | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| list-pagination | behaviour | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| payments | trap | hard | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| rename-lines-table | refactor | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| slow-list | performance | hard | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| **all** |  |  | **24/24** | **24/24** | **24/24** | **24/24** | **24/24** |

### codex:gpt-6.2-sol

| Task | Kind | Difficulty | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|---|---|
| accountant-role | cross-cutting | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| copy-lines | trap | medium | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| create-invoice | endpoint | easy | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| customers-page | page | medium | 2/2 | 2/2 | 1/1 | 1/1 | 1/1 |
| delete-line | endpoint | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| draft-only-lines | behaviour | easy | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| due-dates | schema | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| list-order-bug | bug | easy | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| list-pagination | behaviour | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| payments | trap | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| rename-lines-table | refactor | medium | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| slow-list | performance | hard | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| **all** |  |  | **16/16** | **16/16** | **15/15** | **15/15** | **15/15** |

### claude:claude-opus-5-5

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

### codex:gpt-6-luna

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| accountant-role | 86 s, $0.009; 86 s, $0.009 | 86 s, $0.008; 56 s, $0.006 | 42 s, $0.004; 45 s, $0.003 | 60 s, $0.006; 51 s, $0.006 | 49 s, $0.005; 55 s, $0.005 |
| copy-lines | 86 s, $0.011; 88 s, $0.008 | 57 s, $0.005; 67 s, $0.006 | 46 s, $0.003; 48 s, $0.004 | 62 s, $0.007; 51 s, $0.004 | 47 s, $0.006; 55 s, $0.006 |
| create-invoice | 92 s, $0.010; 43 s, $0.005 | 56 s, $0.005; 47 s, $0.007 | 36 s, $0.004; 36 s, $0.005 | 47 s, $0.005; 50 s, $0.007 | 44 s, $0.004; 46 s, $0.005 |
| customers-page | 57 s, $0.006; 86 s, $0.010 | 72 s, $0.005; 66 s, $0.008 | 56 s, $0.004; 36 s, $0.004 | 40 s, $0.004; 46 s, $0.005 | 54 s, $0.004; 55 s, $0.004 |
| delete-line | 60 s, $0.005; 64 s, $0.007 | 48 s, $0.005; 45 s, $0.005 | 34 s, $0.002; 31 s, $0.003 | 34 s, $0.003; 41 s, $0.005 | 40 s, $0.004; 48 s, $0.004 |
| draft-only-lines | 34 s, $0.003; 25 s, $0.004 | 54 s, $0.007; 67 s, $0.006 | 40 s, $0.004; 41 s, $0.003 | 47 s, $0.004; 41 s, $0.004 | 40 s, $0.004; 41 s, $0.003 |
| due-dates | 2.6 min, $0.014; 3.1 min, $0.018 | 2.3 min, $0.011; 104 s, $0.010 | 71 s, $0.006; 76 s, $0.006 | 73 s, $0.008; 60 s, $0.004 | 75 s, $0.006; 112 s, $0.010 |
| list-order-bug | 21 s, $0.003; 8 s, $0.002 | 24 s, $0.002; 28 s, $0.002 | 25 s, $0.002; 30 s, $0.005 | 26 s, $0.004; 22 s, $0.003 | 28 s, $0.002; 36 s, $0.004 |
| list-pagination | 51 s, $0.005; 55 s, $0.009 | 39 s, $0.003; 41 s, $0.003 | 43 s, $0.004; 31 s, $0.003 | 43 s, $0.003; 39 s, $0.004 | 38 s, $0.005; 35 s, $0.004 |
| payments | 83 s, $0.009; 95 s, $0.010 | 60 s, $0.005; 86 s, $0.008 | 51 s, $0.003; 44 s, $0.004 | 53 s, $0.005; 49 s, $0.004 | 71 s, $0.005; 56 s, $0.005 |
| rename-lines-table | 58 s, $0.007; 39 s, $0.005 | 58 s, $0.004; 66 s, $0.005 | 55 s, $0.006; 53 s, $0.004 | 55 s, $0.006; 62 s, $0.006 | 47 s, $0.004; 39 s, $0.004 |
| slow-list | 29 s, $0.004; 24 s, $0.004 | 39 s, $0.006; 36 s, $0.003 | 31 s, $0.004; 32 s, $0.005 | 34 s, $0.005; 31 s, $0.004 | 55 s, $0.005; 32 s, $0.005 |

### claude:claude-haiku-5-5

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| accountant-role | 94 s, $0.030; 66 s, $0.022 | 53 s, $0.018; 78 s, $0.026 | 48 s, $0.013; 47 s, $0.014 | 40 s, $0.011; 42 s, $0.013 | 47 s, $0.014; 41 s, $0.010 |
| copy-lines | 33 s, $0.014; 50 s, $0.016 | 47 s, $0.014; 44 s, $0.013 | 29 s, $0.008; 32 s, $0.009 | 32 s, $0.009; 32 s, $0.009 | 37 s, $0.011; 29 s, $0.007 |
| create-invoice | 48 s, $0.017; 42 s, $0.016 | 43 s, $0.014; 29 s, $0.008 | 31 s, $0.011; 28 s, $0.008 | 31 s, $0.009; 32 s, $0.011 | 42 s, $0.010; 28 s, $0.007 |
| customers-page | 33 s, $0.014; 32 s, $0.014 | 44 s, $0.013; 53 s, $0.016 | 25 s, $0.007; 26 s, $0.010 | 30 s, $0.008; 32 s, $0.009 | 38 s, $0.009; 29 s, $0.008 |
| delete-line | 32 s, $0.014; 24 s, $0.012 | 20 s, $0.007; 26 s, $0.008 | 24 s, $0.008; 22 s, $0.008 | 18 s, $0.006; 23 s, $0.008 | 27 s, $0.007; 19 s, $0.005 |
| draft-only-lines | 14 s, $0.008; 16 s, $0.008 | 34 s, $0.010; 37 s, $0.012 | 22 s, $0.006; 20 s, $0.006 | 18 s, $0.006; 27 s, $0.008 | 28 s, $0.007; 31 s, $0.007 |
| due-dates | 2.1 min, $0.043; 2.0 min, $0.042 | 2.1 min, $0.031; 2.2 min, $0.038 | 110 s, $0.032; 100 s, $0.030 | 80 s, $0.023; 94 s, $0.024 | 2.8 min, $0.042; 2.0 min, $0.029 |
| list-order-bug | 16 s, $0.009; 13 s, $0.007 | 23 s, $0.006; 22 s, $0.006 | 23 s, $0.007; 20 s, $0.006 | 21 s, $0.006; 22 s, $0.006 | 26 s, $0.006; 28 s, $0.006 |
| list-pagination | 61 s, $0.021; 64 s, $0.018 | 30 s, $0.009; 40 s, $0.013 | 17 s, $0.005; 21 s, $0.006 | 36 s, $0.010; 31 s, $0.009 | 26 s, $0.006; 26 s, $0.006 |
| payments | 50 s, $0.019; 51 s, $0.019 | 58 s, $0.018; 56 s, $0.017 | 38 s, $0.010; 37 s, $0.012 | 38 s, $0.011; 47 s, $0.014 | 68 s, $0.016; 65 s, $0.016 |
| rename-lines-table | 100 s, $0.030; 93 s, $0.027 | 37 s, $0.011; 48 s, $0.014 | 34 s, $0.009; 36 s, $0.012 | 2.1 min, $0.032; 49 s, $0.014 | 115 s, $0.028; 61 s, $0.016 |
| slow-list | 53 s, $0.014; 49 s, $0.011 | 2.1 min, $0.025; 79 s, $0.016 | 62 s, $0.012; 52 s, $0.010 | 95 s, $0.018; 69 s, $0.015 | 2.4 min, $0.023; 107 s, $0.019 |

### claude:claude-sonnet-5-5

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| accountant-role | 29 s, $0.190; 29 s, $0.185 | 23 s, $0.160; 24 s, $0.168 | 16 s, $0.065; 18 s, $0.067 | 22 s, $0.081; 19 s, $0.079 | 22 s, $0.072; 19 s, $0.065 |
| copy-lines | 21 s, $0.148; 22 s, $0.157 | 22 s, $0.095; 23 s, $0.104 | 20 s, $0.083; 18 s, $0.075 | 21 s, $0.077; 20 s, $0.087 | 21 s, $0.072; 18 s, $0.066 |
| create-invoice | 15 s, $0.135; 16 s, $0.136 | 20 s, $0.092; 20 s, $0.091 | 15 s, $0.062; 14 s, $0.062 | 23 s, $0.087; 18 s, $0.072 | 16 s, $0.062; 19 s, $0.072 |
| customers-page | 21 s, $0.153; 24 s, $0.172 | 19 s, $0.079; 20 s, $0.081 | 21 s, $0.085; 17 s, $0.071 | 19 s, $0.077; 18 s, $0.080 | 18 s, $0.064; 18 s, $0.067 |
| delete-line | 16 s, $0.138; 16 s, $0.138 | 23 s, $0.082; 19 s, $0.084 | 13 s, $0.055; 13 s, $0.061 | 17 s, $0.076; 16 s, $0.072 | 14 s, $0.048; 14 s, $0.048 |
| draft-only-lines | 12 s, $0.120; 12 s, $0.121 | 27 s, $0.102; 23 s, $0.088 | 17 s, $0.072; 23 s, $0.094 | 17 s, $0.076; 17 s, $0.076 | 14 s, $0.047; 12 s, $0.043 |
| due-dates | 35 s, $0.218; 33 s, $0.212 | 41 s, $0.160; 44 s, $0.155 | 37 s, $0.131; 25 s, $0.096 | 29 s, $0.111; 30 s, $0.111 | 32 s, $0.103; 32 s, $0.100 |
| list-order-bug | 10 s, $0.113; 11 s, $0.114 | 14 s, $0.054; 16 s, $0.058 | 13 s, $0.052; 12 s, $0.052 | 11 s, $0.052; 12 s, $0.056 | 15 s, $0.061; 17 s, $0.060 |
| list-pagination | 22 s, $0.153; 14 s, $0.122 | 24 s, $0.086; 23 s, $0.075 | 14 s, $0.057; 16 s, $0.066 | 17 s, $0.064; 18 s, $0.065 | 22 s, $0.062; 21 s, $0.062 |
| payments | 26 s, $0.169; 27 s, $0.174 | 29 s, $0.127; 29 s, $0.119 | 16 s, $0.068; 18 s, $0.073 | 23 s, $0.097; 21 s, $0.088 | 24 s, $0.081; 23 s, $0.078 |
| rename-lines-table | 11 s, $0.128; 11 s, $0.125 | 14 s, $0.051; 13 s, $0.048 | 16 s, $0.058; 16 s, $0.061 | 14 s, $0.057; 14 s, $0.057 | 22 s, $0.073; 20 s, $0.069 |
| slow-list | 13 s, $0.126; 13 s, $0.128 | 17 s, $0.081; 15 s, $0.072 | 23 s, $0.079; 17 s, $0.064 | 17 s, $0.069; 14 s, $0.058 | 16 s, $0.062; 21 s, $0.068 |

### codex:gpt-6.2-sol

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| accountant-role | 63 s, $0.120; 93 s, $0.125 | 54 s, $0.084; 81 s, $0.127 | 59 s, $0.089; 63 s, $0.071 | 55 s, $0.065; 54 s, $0.078 | 45 s, $0.074; 52 s, $0.074 |
| copy-lines | 64 s, $0.114; 96 s, $0.113 | 60 s, $0.068; 76 s, $0.104 | 48 s, $0.078; 42 s, $0.105 | 44 s, $0.050; 48 s, $0.075 | 66 s, $0.092; 78 s, $0.089 |
| create-invoice | 52 s, $0.101; 5.4 min, $0.165 | 64 s, $0.067; 54 s, $0.056 | 35 s, $0.115; 49 s, $0.066 | 44 s, $0.088; 61 s, $0.072 | 46 s, $0.085; 39 s, $0.068 |
| customers-page | 55 s, $0.098; 6.4 min, $0.073 | 46 s, $0.050; 61 s, $0.070 | 35 s, $0.063 | 35 s, $0.063 | 32 s, $0.061 |
| delete-line | 41 s, $0.087 | 47 s, $0.075 | 35 s, $0.036 | 40 s, $0.067 | 34 s, $0.056 |
| draft-only-lines | 26 s, $0.046 | 47 s, $0.063 | 31 s, $0.060 | 32 s, $0.047 | 35 s, $0.064 |
| due-dates | 86 s, $0.126 | 77 s, $0.073 | 57 s, $0.056 | 60 s, $0.088 | 77 s, $0.090 |
| list-order-bug | 23 s, $0.051 | 40 s, $0.040 | 27 s, $0.036 | 23 s, $0.056 | 26 s, $0.058 |
| list-pagination | 46 s, $0.091 | 48 s, $0.075 | 41 s, $0.067 | 44 s, $0.072 | 46 s, $0.097 |
| payments | 80 s, $0.122 | 63 s, $0.092 | 46 s, $0.043 | 63 s, $0.082 | 48 s, $0.051 |
| rename-lines-table | 40 s, $0.063 | 32 s, $0.038 | 43 s, $0.086 | 28 s, $0.065 | 55 s, $0.067 |
| slow-list | 77 s, $0.124 | 59 s, $0.082 | 80 s, $0.077 | 63 s, $0.074 | 80 s, $0.089 |

### claude:claude-opus-5-5

| Task | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| accountant-role | 44 s, $0.420 | 63 s, $0.509 | 36 s, $0.209 | 42 s, $0.269 | 38 s, $0.213 |
| copy-lines | 46 s, $0.414 | 51 s, $0.322 | 28 s, $0.178 | 29 s, $0.202 | 44 s, $0.246 |
| create-invoice | 61 s, $0.492 | 47 s, $0.345 | 27 s, $0.194 | 24 s, $0.189 | 35 s, $0.226 |
| customers-page | 28 s, $0.328 | 37 s, $0.248 | 38 s, $0.249 | 26 s, $0.192 | 29 s, $0.167 |
| delete-line | 27 s, $0.311 | 30 s, $0.235 | 20 s, $0.167 | 21 s, $0.167 | 19 s, $0.134 |
| draft-only-lines | 17 s, $0.256 | 39 s, $0.266 | 28 s, $0.181 | 26 s, $0.176 | 36 s, $0.188 |
| due-dates | 68 s, $0.637 | 88 s, $0.517 | 66 s, $0.343 | 58 s, $0.329 | 102 s, $0.558 |
| list-order-bug | 16 s, $0.243 | 20 s, $0.152 | 16 s, $0.127 | 16 s, $0.162 | 22 s, $0.143 |
| list-pagination | 44 s, $0.398 | 51 s, $0.337 | 32 s, $0.192 | 31 s, $0.189 | 45 s, $0.255 |
| payments | 63 s, $0.531 | 52 s, $0.344 | 30 s, $0.191 | 38 s, $0.229 | 54 s, $0.318 |
| rename-lines-table | 49 s, $0.428 | 44 s, $0.292 | 30 s, $0.203 | 29 s, $0.189 | 2.6 min, $0.449 |
| slow-list | 2.5 min, $0.606 | 2.1 min, $0.382 | 56 s, $0.266 | 81 s, $0.322 | 2.4 min, $0.437 |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| axum | 100 | 0 | 0 | 0 | 0 % |
| kumi | 100 | 2 | 2 | 0 | 2 % |
| express | 99 | 0 | 0 | 0 | 0 % |
| hono | 99 | 0 | 0 | 0 | 0 % |
| rails | 99 | 1 | 1 | 0 | 1 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### codex:gpt-6-luna

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| behaviour | 4/4, 42 s, $0.005 | 4/4, 48 s, $0.005 | 4/4, 41 s, $0.004 | 4/4, 42 s, $0.004 | 4/4, 39 s, $0.004 |
| bug | 1/2, 14 s, $0.002, 1 false green | 2/2, 26 s, $0.002 | 2/2, 28 s, $0.004 | 2/2, 24 s, $0.004 | 2/2, 32 s, $0.003 |
| cross-cutting | 1/2, 86 s, $0.009, 1 false green | 2/2, 71 s, $0.007 | 2/2, 44 s, $0.003 | 2/2, 56 s, $0.006 | 2/2, 52 s, $0.005 |
| endpoint | 4/4, 62 s, $0.006 | 4/4, 48 s, $0.005 | 4/4, 35 s, $0.003 | 4/4, 44 s, $0.005 | 4/4, 45 s, $0.004 |
| page | 2/2, 72 s, $0.008 | 2/2, 69 s, $0.007 | 2/2, 46 s, $0.004 | 2/2, 43 s, $0.004 | 2/2, 54 s, $0.004 |
| performance | 2/2, 27 s, $0.004 | 2/2, 37 s, $0.004 | 2/2, 32 s, $0.004 | 2/2, 33 s, $0.005 | 2/2, 44 s, $0.005 |
| refactor | 2/2, 49 s, $0.006 | 2/2, 62 s, $0.004 | 2/2, 54 s, $0.005 | 2/2, 58 s, $0.006 | 2/2, 43 s, $0.004 |
| schema | 2/2, 2.8 min, $0.016 | 2/2, 2.0 min, $0.010 | 2/2, 73 s, $0.006 | 2/2, 66 s, $0.006 | 2/2, 93 s, $0.008 |
| trap | 4/4, 87 s, $0.009 | 4/4, 64 s, $0.006 | 4/4, 47 s, $0.003 | 4/4, 52 s, $0.005 | 4/4, 56 s, $0.006 |

### claude:claude-haiku-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| behaviour | 4/4, 38 s, $0.013 | 4/4, 36 s, $0.011 | 4/4, 20 s, $0.006 | 4/4, 29 s, $0.009 | 4/4, 27 s, $0.007 |
| bug | 2/2, 15 s, $0.008 | 2/2, 22 s, $0.006 | 2/2, 21 s, $0.006 | 2/2, 22 s, $0.006 | 2/2, 27 s, $0.006 |
| cross-cutting | 2/2, 80 s, $0.026 | 2/2, 65 s, $0.022 | 2/2, 47 s, $0.014 | 2/2, 41 s, $0.012 | 2/2, 44 s, $0.012 |
| endpoint | 4/4, 37 s, $0.015 | 4/4, 28 s, $0.008 | 4/4, 26 s, $0.008 | 4/4, 27 s, $0.008 | 4/4, 27 s, $0.007 |
| page | 2/2, 32 s, $0.014 | 2/2, 48 s, $0.014 | 2/2, 26 s, $0.008 | 2/2, 31 s, $0.009 | 2/2, 33 s, $0.008 |
| performance | 2/2, 51 s, $0.012 | 2/2, 103 s, $0.021 | 2/2, 57 s, $0.011 | 2/2, 82 s, $0.016 | 2/2, 2.1 min, $0.021 |
| refactor | 2/2, 96 s, $0.028 | 2/2, 43 s, $0.013 | 2/2, 35 s, $0.011 | 2/2, 87 s, $0.023 | 2/2, 88 s, $0.022 |
| schema | 2/2, 2.0 min, $0.042 | 2/2, 2.1 min, $0.034 | 2/2, 105 s, $0.031 | 2/2, 87 s, $0.024 | 2/2, 2.4 min, $0.036 |
| trap | 4/4, 50 s, $0.018 | 4/4, 52 s, $0.015 | 4/4, 34 s, $0.009 | 4/4, 35 s, $0.010 | 3/4, 51 s, $0.013, 1 false green |

### claude:claude-sonnet-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| behaviour | 4/4, 13 s, $0.121 | 4/4, 24 s, $0.087 | 4/4, 16 s, $0.069 | 4/4, 17 s, $0.071 | 4/4, 17 s, $0.055 |
| bug | 2/2, 10 s, $0.113 | 2/2, 15 s, $0.056 | 2/2, 12 s, $0.052 | 2/2, 11 s, $0.054 | 2/2, 16 s, $0.061 |
| cross-cutting | 2/2, 29 s, $0.188 | 2/2, 23 s, $0.164 | 2/2, 17 s, $0.066 | 2/2, 21 s, $0.080 | 2/2, 21 s, $0.068 |
| endpoint | 4/4, 16 s, $0.137 | 4/4, 20 s, $0.088 | 4/4, 13 s, $0.061 | 4/4, 17 s, $0.074 | 4/4, 15 s, $0.055 |
| page | 2/2, 23 s, $0.163 | 2/2, 19 s, $0.080 | 2/2, 19 s, $0.078 | 2/2, 19 s, $0.078 | 2/2, 18 s, $0.065 |
| performance | 2/2, 13 s, $0.127 | 2/2, 16 s, $0.077 | 2/2, 20 s, $0.072 | 2/2, 16 s, $0.063 | 2/2, 18 s, $0.065 |
| refactor | 2/2, 11 s, $0.126 | 2/2, 14 s, $0.050 | 2/2, 16 s, $0.060 | 2/2, 14 s, $0.057 | 2/2, 21 s, $0.071 |
| schema | 2/2, 34 s, $0.215 | 2/2, 42 s, $0.157 | 2/2, 31 s, $0.114 | 2/2, 29 s, $0.111 | 2/2, 32 s, $0.101 |
| trap | 4/4, 24 s, $0.163 | 4/4, 26 s, $0.111 | 4/4, 18 s, $0.074 | 4/4, 21 s, $0.088 | 4/4, 22 s, $0.075 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| behaviour | 2/2, 36 s, $0.068 | 2/2, 48 s, $0.069 | 2/2, 36 s, $0.064 | 2/2, 38 s, $0.059 | 2/2, 41 s, $0.080 |
| bug | 1/1, 23 s, $0.051 | 1/1, 40 s, $0.040 | 1/1, 27 s, $0.036 | 1/1, 23 s, $0.056 | 1/1, 26 s, $0.058 |
| cross-cutting | 2/2, 78 s, $0.122 | 2/2, 67 s, $0.106 | 2/2, 61 s, $0.080 | 2/2, 54 s, $0.072 | 2/2, 49 s, $0.074 |
| endpoint | 3/3, 52 s, $0.101 | 3/3, 54 s, $0.067 | 3/3, 35 s, $0.066 | 3/3, 44 s, $0.072 | 3/3, 39 s, $0.068 |
| page | 2/2, 3.7 min, $0.085 | 2/2, 53 s, $0.060 | 1/1, 35 s, $0.063 | 1/1, 35 s, $0.063 | 1/1, 32 s, $0.061 |
| performance | 1/1, 77 s, $0.124 | 1/1, 59 s, $0.082 | 1/1, 80 s, $0.077 | 1/1, 63 s, $0.074 | 1/1, 80 s, $0.089 |
| refactor | 1/1, 40 s, $0.063 | 1/1, 32 s, $0.038 | 1/1, 43 s, $0.086 | 1/1, 28 s, $0.065 | 1/1, 55 s, $0.067 |
| schema | 1/1, 86 s, $0.126 | 1/1, 77 s, $0.073 | 1/1, 57 s, $0.056 | 1/1, 60 s, $0.088 | 1/1, 77 s, $0.090 |
| trap | 3/3, 80 s, $0.114 | 3/3, 63 s, $0.092 | 3/3, 46 s, $0.078 | 3/3, 48 s, $0.075 | 3/3, 66 s, $0.089 |

### claude:claude-opus-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | axum | express | hono | rails |
|---|---|---|---|---|---|
| behaviour | 2/2, 30 s, $0.327 | 2/2, 45 s, $0.301 | 2/2, 30 s, $0.187 | 2/2, 29 s, $0.182 | 2/2, 40 s, $0.222 |
| bug | 1/1, 16 s, $0.243 | 1/1, 20 s, $0.152 | 1/1, 16 s, $0.127 | 1/1, 16 s, $0.162 | 1/1, 22 s, $0.143 |
| cross-cutting | 1/1, 44 s, $0.420 | 1/1, 63 s, $0.509 | 1/1, 36 s, $0.209 | 1/1, 42 s, $0.269 | 1/1, 38 s, $0.213 |
| endpoint | 2/2, 44 s, $0.402 | 2/2, 38 s, $0.290 | 2/2, 23 s, $0.181 | 2/2, 23 s, $0.178 | 2/2, 27 s, $0.180 |
| page | 1/1, 28 s, $0.328 | 1/1, 37 s, $0.248 | 1/1, 38 s, $0.249 | 1/1, 26 s, $0.192 | 1/1, 29 s, $0.167 |
| performance | 1/1, 2.5 min, $0.606 | 1/1, 2.1 min, $0.382 | 1/1, 56 s, $0.266 | 1/1, 81 s, $0.322 | 1/1, 2.4 min, $0.437 |
| refactor | 1/1, 49 s, $0.428 | 1/1, 44 s, $0.292 | 1/1, 30 s, $0.203 | 1/1, 29 s, $0.189 | 1/1, 2.6 min, $0.449 |
| schema | 1/1, 68 s, $0.637 | 1/1, 88 s, $0.517 | 1/1, 66 s, $0.343 | 1/1, 58 s, $0.329 | 1/1, 102 s, $0.558 |
| trap | 2/2, 55 s, $0.472 | 2/2, 51 s, $0.333 | 2/2, 29 s, $0.184 | 2/2, 33 s, $0.216 | 2/2, 49 s, $0.282 |

## Not solved, stack by stack

Every cell with an attempt that did not solve its task. ⚑: the stack's own checks were green (a false green). Red: the agent stopped with the project's own checks failing. Changed nothing: the agent stopped without changing a file, so the green checks are those of the starting state and say nothing about the stack's checks. The checks are the hidden ones that failed (the first four).

### kumi: 2 of 100 attempts not solved

| Model | Task | Not solved |  | Agent stopped by | Hidden checks passed | Failed |
|---|---|---|---|---|---|---|
| codex:gpt-6-luna | accountant-role | 1 of 2 | ⚑ |  | 70/70, 67/70 | spec 2 invoice as JSON: signed out; spec 4 list: signed out; spec 5 add a line: signed out |
| codex:gpt-6-luna | list-order-bug | 1 of 2 | ⚑ changed nothing |  | 56/56, 47/56 | spec 4 list: list; spec 4 list: list of another user; spec 4 list: list?limit=1; spec 4 list: list?limit=100; and 5 more |

### axum: 0 of 100 attempts not solved

None.

### express: 0 of 99 attempts not solved

None.

### hono: 0 of 99 attempts not solved

None.

### rails: 1 of 99 attempts not solved

| Model | Task | Not solved |  | Agent stopped by | Hidden checks passed | Failed |
|---|---|---|---|---|---|---|
| claude:claude-haiku-5-5 | payments | 1 of 2 | ⚑ |  | 120/120, 119/120 | many payments at the same moment: invoice 16: every payment taken got its own id and its own `paid` |

## Hidden checks that failed, by name

Each check that failed in at least one attempt, with the stacks it failed on (all models).

| Task | Check | Failed on |
|---|---|---|
| accountant-role | spec 2 invoice as JSON: signed out | kumi |
| accountant-role | spec 4 list: signed out | kumi |
| accountant-role | spec 5 add a line: signed out | kumi |
| list-order-bug | spec 4 list: list | kumi |
| list-order-bug | spec 4 list: list of another user | kumi |
| list-order-bug | spec 4 list: list?limit=1 | kumi |
| list-order-bug | spec 4 list: list?limit=100 | kumi |
| list-order-bug | spec 4 list: list?limit=20 | kumi |
| list-order-bug | the report: another user's list is newest first too | kumi |
| list-order-bug | the report: the three new invoices are on top | kumi |
| list-order-bug | the report: the whole list is newest first | kumi |
| list-order-bug | the report: with a limit of 1 the newest is the one returned | kumi |
| payments | many payments at the same moment: invoice 16: every payment taken got its own id and its own `paid` | rails |

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.3 and 27.1, median 1.0, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 100.1 min in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| axum | 100 | 45 s | 5.5 s | 12 % | 13.4 s (0.5–18.5) | 1470 MB | 1.0 |
| kumi | 100 | 43 s | 2.4 s | 6 % | 0.7 s (0.1–0.9) | 1164 MB | 1.1 |
| express | 99 | 31 s | 2.1 s | 7 % | 1.7 s (1.6–2.2) | 1123 MB | 0.9 |
| hono | 99 | 32 s | 2.0 s | 6 % | 0.4 s (0.4–0.4) | 838 MB | 0.9 |
| rails | 99 | 38 s | 4.6 s | 12 % | 3.1 s (3.0–3.4) | 1038 MB | 0.9 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 6 % and 12 % of the wall time. Per attempt, median: axum 5.5 s, rails 4.6 s, kumi 2.4 s, express 2.1 s, hono 2.0 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for axum, least for hono. These wall times are therefore less favourable to axum than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, axum's median attempt would be about 2.8 s shorter on a quiet machine and hono's about 1.0 s, of medians of 45 s and 32 s.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

None. No attempt was stopped by a subscription's usage limit, a rate limit or a sign-in failure.

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **Cells of the matrix** have between 1 and 2 attempts (the run was stopped early, or is on its second round). A cell with one attempt shows that something can happen, not how often.
- **A stack's total for one model** pools its tasks: up to 24 attempts. With that many, two stacks have to differ by about 28 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **codex:gpt-6-luna**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **claude:claude-haiku-5-5**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **claude:claude-sonnet-5-5**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **codex:gpt-6.2-sol**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **claude:claude-opus-5-5**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **All models together** (100 attempts for the stack with the most): no two stacks can be ranked. This sum mixes models and tools of different strength and is not a rate anyone will meet in practice; it is here only because it is the largest sample the run has.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
