# Agents on the same tasks, stack by stack

**Multi-provider subscription benchmark across all 15 tasks (12 core + 3 hard multi-feature) on kumi, express and rails with Claude Sonnet 5.5, Gemini 4 Neon, Codex GPT-6.2-Sol, and Grok 4.7.**

180 attempts: 15 tasks, 3 stacks (kumi, express, rails), 4 models. First attempt started 2026-12-10T16:52:07Z, the last one 2026-12-11T12:12:53Z (UTC), on AMD Ryzen 5 3600 6-Core Processor (12 threads, 63 GB), using 4 threads. Limits per attempt: 1800 s, 200 actions, $2.0, 8192 MB of memory and 3600 s of CPU time for the agent and everything it starts (cgroup). 

- `claude:claude-sonnet-5-5`, 2.1.345 (Claude Code): 45 of 45 cells have an attempt (complete)
- `codex:gpt-6.2-sol`, codex-cli 0.176.0: 45 of 45 cells have an attempt (complete)
- `grok:grok-4.7-build-fast`, grok 1.0.106 (f5c6f2a85b5a) [alpha]: 45 of 45 cells have an attempt (complete)
- `antigravity:gemini-4-neon`, 1.5.28: 45 of 45 cells have an attempt (complete)

**Dollars are not what was paid.** The runs were made on subscription logins, where nothing is billed per token. The dollar figure of an attempt is what the tokens it used cost at the provider's API list prices (`prices.json`: read 2026-12-03 from the providers' own pricing pages, with the source per model): input, cached input, cache writes by class, output.
- `claude:claude-sonnet-5-5`: the tool's own figure for the same 45 attempts adds up to $3.51; the price table gives $3.51 (the same).
- The cost of 90 attempts is unknown (no price for the model, or the tool reported no tokens).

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
| claude:claude-sonnet-5-5 | express 15/15, kumi 15/15, rails 15/15 | kumi 16 s, rails 17 s, express 19 s | rails $0.064, kumi $0.075, express $0.080 | express 0, kumi 0, rails 0 |
| codex:gpt-6.2-sol | express 15/15, kumi 15/15, rails 15/15 | kumi 48 s, express 50 s, rails 66 s | express $0.063, kumi $0.071, rails $0.089 | express 0, kumi 0, rails 0 |
| grok:grok-4.7-build-fast | express 15/15, kumi 15/15, rails 15/15 | express 3.8 min, rails 4.9 min, kumi 5.2 min |  | express 0, kumi 0, rails 0 |
| antigravity:gemini-4-neon | express 15/15, kumi 15/15, rails 15/15 | express 114 s, kumi 2.4 min, rails 3.0 min |  | express 0, kumi 0, rails 0 |

## By model and stack

Time is the wall time of the agent; cost is per attempt at a task. Medians over all attempts, and in brackets over the solved ones only.

| Model | Stack | Solved | Rate (95 % interval) | Median time (solved only) | Median cost per task (solved only) | Median CPU time | Failed check rounds per attempt | False greens | Stopped red | Agent stopped by a limit or failed | Total cost |
|---|---|---|---|---|---|---|---|---|---|---|---|
| antigravity:gemini-4-neon | express | 15 of 15 | 100 % (80 %–100 %) | 114 s (114 s) | – (–) | 3.5 s | – | 0 | 0 | 0 | $0.000 (+15 unknown) |
| antigravity:gemini-4-neon | kumi | 15 of 15 | 100 % (80 %–100 %) | 2.4 min (2.4 min) | – (–) | 3.5 s | – | 0 | 0 | 0 | $0.000 (+15 unknown) |
| antigravity:gemini-4-neon | rails | 15 of 15 | 100 % (80 %–100 %) | 3.0 min (3.0 min) | – (–) | 13.9 s | – | 0 | 0 | 0 | $0.000 (+15 unknown) |
| claude:claude-sonnet-5-5 | express | 15 of 15 | 100 % (80 %–100 %) | 19 s (19 s) | $0.080 ($0.080) | 1.2 s | 0.00 | 0 | 0 | 0 | $1.11 |
| claude:claude-sonnet-5-5 | kumi | 15 of 15 | 100 % (80 %–100 %) | 16 s (16 s) | $0.075 ($0.075) | 0.9 s | 0.20 | 0 | 0 | 0 | $1.32 |
| claude:claude-sonnet-5-5 | rails | 15 of 15 | 100 % (80 %–100 %) | 17 s (17 s) | $0.064 ($0.064) | 2.7 s | 0.33 | 0 | 0 | 0 | $1.07 |
| codex:gpt-6.2-sol | express | 15 of 15 | 100 % (80 %–100 %) | 50 s (50 s) | $0.063 ($0.063) | 2.2 s | 0.13 | 0 | 0 | 0 | $0.998 |
| codex:gpt-6.2-sol | kumi | 15 of 15 | 100 % (80 %–100 %) | 48 s (48 s) | $0.071 ($0.071) | 1.9 s | 0.20 | 0 | 0 | 0 | $1.29 |
| codex:gpt-6.2-sol | rails | 15 of 15 | 100 % (80 %–100 %) | 66 s (66 s) | $0.089 ($0.089) | 7.3 s | 0.13 | 0 | 1 | 0 | $1.19 |
| grok:grok-4.7-build-fast | express | 15 of 15 | 100 % (80 %–100 %) | 3.8 min (3.8 min) | – (–) | 9.9 s | – | 0 | 0 | 0 | $0.000 (+15 unknown) |
| grok:grok-4.7-build-fast | kumi | 15 of 15 | 100 % (80 %–100 %) | 5.2 min (5.2 min) | – (–) | 20.2 s | – | 0 | 1 | 1 timeout | $0.000 (+15 unknown) |
| grok:grok-4.7-build-fast | rails | 15 of 15 | 100 % (80 %–100 %) | 4.9 min (4.9 min) | – (–) | 21.2 s | – | 0 | 0 | 0 | $0.000 (+15 unknown) |

## The matrix

Solved attempts of all attempts, per task and stack. An empty cell has no attempt yet.

### claude:claude-sonnet-5-5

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

### grok:grok-4.7-build-fast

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

### antigravity:gemini-4-neon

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

### claude:claude-sonnet-5-5

| Task | kumi | express | rails |
|---|---|---|---|
| accountant-role | 20 s, $0.100 | 20 s, $0.080 | 17 s, $0.064 |
| bulk-send | 34 s, $0.146 | 21 s, $0.084 | 23 s, $0.086 |
| copy-lines | 17 s, $0.081 | 18 s, $0.080 | 18 s, $0.069 |
| create-invoice | 13 s, $0.048 | 13 s, $0.060 | 16 s, $0.062 |
| credit-notes | 34 s, $0.144 | 23 s, $0.093 | 39 s, $0.128 |
| customer-statement | 30 s, $0.132 | 22 s, $0.090 | 22 s, $0.088 |
| customers-page | 16 s, $0.075 | 19 s, $0.076 | 17 s, $0.064 |
| delete-line | 15 s, $0.074 | 12 s, $0.063 | 13 s, $0.047 |
| draft-only-lines | 10 s, $0.059 | 22 s, $0.088 | 17 s, $0.054 |
| due-dates | 30 s, $0.145 | 23 s, $0.093 | 29 s, $0.096 |
| list-order-bug | 8 s, $0.049 | 12 s, $0.053 | 14 s, $0.053 |
| list-pagination | 12 s, $0.060 | 21 s, $0.080 | 15 s, $0.052 |
| payments | 19 s, $0.088 | 17 s, $0.072 | 20 s, $0.077 |
| rename-lines-table | 12 s, $0.070 | 12 s, $0.056 | 17 s, $0.063 |
| slow-list | 9 s, $0.052 | 10 s, $0.045 | 23 s, $0.073 |

### codex:gpt-6.2-sol

| Task | kumi | express | rails |
|---|---|---|---|
| accountant-role | 42 s, $0.049 | 47 s, $0.070 | 46 s, $0.070 |
| bulk-send | 66 s, $0.071 | 61 s, $0.071 | 82 s, $0.117 |
| copy-lines | 48 s, $0.101 | 51 s, $0.048 | 72 s, $0.089 |
| create-invoice | 37 s, $0.052 | 39 s, $0.045 | 40 s, $0.071 |
| credit-notes | 106 s, $0.179 | 115 s, $0.099 | 107 s, $0.121 |
| customer-statement | 85 s, $0.122 | 78 s, $0.109 | 101 s, $0.092 |
| customers-page | 32 s, $0.090 | 35 s, $0.063 | 39 s, $0.042 |
| delete-line | 36 s, $0.058 | 36 s, $0.037 | 37 s, $0.060 |
| draft-only-lines | 32 s, $0.060 | 34 s, $0.036 | 33 s, $0.029 |
| due-dates | 60 s, $0.096 | 81 s, $0.080 | 106 s, $0.091 |
| list-order-bug | 30 s, $0.040 | 28 s, $0.031 | 27 s, $0.096 |
| list-pagination | 52 s, $0.067 | 58 s, $0.055 | 47 s, $0.046 |
| payments | 71 s, $0.126 | 50 s, $0.052 | 66 s, $0.069 |
| rename-lines-table | 26 s, $0.043 | 32 s, $0.105 | 87 s, $0.094 |
| slow-list | 54 s, $0.133 | 79 s, $0.097 | 66 s, $0.101 |

### grok:grok-4.7-build-fast

| Task | kumi | express | rails |
|---|---|---|---|
| accountant-role | 3.9 min, – | 2.4 min, – | 3.5 min, – |
| bulk-send | 9.7 min, – | 3.1 min, – | 8.7 min, – |
| copy-lines | 5.8 min, – | 3.8 min, – | 5.7 min, – |
| create-invoice | 5.2 min, – | 4.9 min, – | 5.8 min, – |
| credit-notes | 15.0 min, – | 7.8 min, – | 8.3 min, – |
| customer-statement | 5.7 min, – | 4.8 min, – | 6.6 min, – |
| customers-page | 3.5 min, – | 3.0 min, – | 4.9 min, – |
| delete-line | 2.6 min, – | 2.6 min, – | 3.5 min, – |
| draft-only-lines | 3.6 min, – | 2.1 min, – | 3.7 min, – |
| due-dates | 3.6 min, – | 5.5 min, – | 7.9 min, – |
| list-order-bug | 81 s, – | 29 s, – | 2.1 min, – |
| list-pagination | 5.3 min, – | 5.0 min, – | 4.1 min, – |
| payments | 7.8 min, – | 4.6 min, – | 4.5 min, – |
| rename-lines-table | 3.9 min, – | 2.7 min, – | 4.3 min, – |
| slow-list | 5.7 min, – | 4.4 min, – | 9.5 min, – |

### antigravity:gemini-4-neon

| Task | kumi | express | rails |
|---|---|---|---|
| accountant-role | 2.5 min, – | 96 s, – | 2.3 min, – |
| bulk-send | 3.0 min, – | 2.2 min, – | 4.0 min, – |
| copy-lines | 2.1 min, – | 114 s, – | 3.0 min, – |
| create-invoice | 119 s, – | 93 s, – | 2.5 min, – |
| credit-notes | 3.0 min, – | 2.4 min, – | 5.2 min, – |
| customer-statement | 3.0 min, – | 2.5 min, – | 4.0 min, – |
| customers-page | 2.2 min, – | 81 s, – | 2.5 min, – |
| delete-line | 2.1 min, – | 92 s, – | 98 s, – |
| draft-only-lines | 63 s, – | 110 s, – | 2.5 min, – |
| due-dates | 3.2 min, – | 2.9 min, – | 4.5 min, – |
| list-order-bug | 70 s, – | 64 s, – | 87 s, – |
| list-pagination | 2.4 min, – | 118 s, – | 2.4 min, – |
| payments | 2.8 min, – | 2.3 min, – | 4.2 min, – |
| rename-lines-table | 110 s, – | 110 s, – | 4.1 min, – |
| slow-list | 3.6 min, – | 3.4 min, – | 4.8 min, – |

## False greens

The stack's own build, check and tests passed when the agent stopped, and the hidden checks did not. Per stack, over every model:

| Stack | Attempts | Not solved | of them false green | of them stopped red | False greens of all attempts |
|---|---|---|---|---|---|
| express | 60 | 0 | 0 | 0 | 0 % |
| kumi | 60 | 0 | 0 | 1 | 0 % |
| rails | 60 | 0 | 0 | 1 | 0 % |

A false green is the case a team does not notice: the agent says it is done, the project's checks agree, and the change is wrong. A stack with fewer of them gives its checks more to say; a stack can also have few because its agents stop red more often, so read the two columns together.

## By kind of work

### claude:claude-sonnet-5-5

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express | rails |
|---|---|---|---|
| behaviour | 2/2, 11 s, $0.059 | 2/2, 21 s, $0.084 | 2/2, 16 s, $0.053 |
| bug | 1/1, 8 s, $0.049 | 1/1, 12 s, $0.053 | 1/1, 14 s, $0.053 |
| cross-cutting | 1/1, 20 s, $0.100 | 1/1, 20 s, $0.080 | 1/1, 17 s, $0.064 |
| endpoint | 2/2, 14 s, $0.061 | 2/2, 13 s, $0.061 | 2/2, 14 s, $0.054 |
| multi-feature | 3/3, 34 s, $0.144 | 3/3, 22 s, $0.090 | 3/3, 23 s, $0.088 |
| page | 1/1, 16 s, $0.075 | 1/1, 19 s, $0.076 | 1/1, 17 s, $0.064 |
| performance | 1/1, 9 s, $0.052 | 1/1, 10 s, $0.045 | 1/1, 23 s, $0.073 |
| refactor | 1/1, 12 s, $0.070 | 1/1, 12 s, $0.056 | 1/1, 17 s, $0.063 |
| schema | 1/1, 30 s, $0.145 | 1/1, 23 s, $0.093 | 1/1, 29 s, $0.096 |
| trap | 2/2, 18 s, $0.085 | 2/2, 18 s, $0.076 | 2/2, 19 s, $0.073 |

### codex:gpt-6.2-sol

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express | rails |
|---|---|---|---|
| behaviour | 2/2, 42 s, $0.064 | 2/2, 46 s, $0.046 | 2/2, 40 s, $0.037 |
| bug | 1/1, 30 s, $0.040 | 1/1, 28 s, $0.031 | 1/1, 27 s, $0.096 |
| cross-cutting | 1/1, 42 s, $0.049 | 1/1, 47 s, $0.070 | 1/1, 46 s, $0.070 |
| endpoint | 2/2, 36 s, $0.055 | 2/2, 38 s, $0.041 | 2/2, 38 s, $0.066 |
| multi-feature | 3/3, 85 s, $0.122 | 3/3, 78 s, $0.099 | 3/3, 101 s, $0.117 |
| page | 1/1, 32 s, $0.090 | 1/1, 35 s, $0.063 | 1/1, 39 s, $0.042 |
| performance | 1/1, 54 s, $0.133 | 1/1, 79 s, $0.097 | 1/1, 66 s, $0.101 |
| refactor | 1/1, 26 s, $0.043 | 1/1, 32 s, $0.105 | 1/1, 87 s, $0.094 |
| schema | 1/1, 60 s, $0.096 | 1/1, 81 s, $0.080 | 1/1, 106 s, $0.091 |
| trap | 2/2, 59 s, $0.113 | 2/2, 51 s, $0.050 | 2/2, 69 s, $0.079 |

### grok:grok-4.7-build-fast

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express | rails |
|---|---|---|---|
| behaviour | 2/2, 4.5 min, – | 2/2, 3.6 min, – | 2/2, 3.9 min, – |
| bug | 1/1, 81 s, – | 1/1, 29 s, – | 1/1, 2.1 min, – |
| cross-cutting | 1/1, 3.9 min, – | 1/1, 2.4 min, – | 1/1, 3.5 min, – |
| endpoint | 2/2, 3.9 min, – | 2/2, 3.8 min, – | 2/2, 4.6 min, – |
| multi-feature | 3/3, 9.7 min, – | 3/3, 4.8 min, – | 3/3, 8.3 min, – |
| page | 1/1, 3.5 min, – | 1/1, 3.0 min, – | 1/1, 4.9 min, – |
| performance | 1/1, 5.7 min, – | 1/1, 4.4 min, – | 1/1, 9.5 min, – |
| refactor | 1/1, 3.9 min, – | 1/1, 2.7 min, – | 1/1, 4.3 min, – |
| schema | 1/1, 3.6 min, – | 1/1, 5.5 min, – | 1/1, 7.9 min, – |
| trap | 2/2, 6.8 min, – | 2/2, 4.2 min, – | 2/2, 5.1 min, – |

### antigravity:gemini-4-neon

Solved of attempts, median time and median cost per attempt.

| Kind | kumi | express | rails |
|---|---|---|---|
| behaviour | 2/2, 103 s, – | 2/2, 114 s, – | 2/2, 2.4 min, – |
| bug | 1/1, 70 s, – | 1/1, 64 s, – | 1/1, 87 s, – |
| cross-cutting | 1/1, 2.5 min, – | 1/1, 96 s, – | 1/1, 2.3 min, – |
| endpoint | 2/2, 2.0 min, – | 2/2, 93 s, – | 2/2, 2.0 min, – |
| multi-feature | 3/3, 3.0 min, – | 3/3, 2.4 min, – | 3/3, 4.0 min, – |
| page | 1/1, 2.2 min, – | 1/1, 81 s, – | 1/1, 2.5 min, – |
| performance | 1/1, 3.6 min, – | 1/1, 3.4 min, – | 1/1, 4.8 min, – |
| refactor | 1/1, 110 s, – | 1/1, 110 s, – | 1/1, 4.1 min, – |
| schema | 1/1, 3.2 min, – | 1/1, 2.9 min, – | 1/1, 4.5 min, – |
| trap | 2/2, 2.5 min, – | 2/2, 2.1 min, – | 2/2, 3.6 min, – |

## Not solved, stack by stack

Every attempt solved its task.

## The machine, and what its load does to the times

The machine did other work during the whole run. Its one-minute load average when an attempt started was between 0.2 and 60.1, median 5.8, on 12 hardware threads (a load equal to the number of threads means every thread is busy). Each attempt records it (`load_before`, `load_after_agent`). Between attempts the harness gave the machine's benchmark lock back and waited for it again: 0 s in all, not part of any attempt's time.

| Stack | Attempts | Median wall time of the agent | Median CPU time of the agent and everything it ran | CPU time as a share of wall time | The project's own build, check and tests, run by the harness afterwards: median (fastest–slowest) | Most memory any attempt used | Median load at the start |
|---|---|---|---|---|---|---|---|
| express | 60 | 80 s | 3.2 s | 4 % | 1.9 s (1.7–8.7) | 880 MB | 8.2 |
| kumi | 60 | 76 s | 2.8 s | 4 % | 13.6 s (0.1–26.3) | 635 MB | 6.3 |
| rails | 60 | 103 s | 10.1 s | 10 % | 3.6 s (3.0–14.2) | 746 MB | 5.8 |

- **Wall time is mostly waiting for the model, on every stack.** CPU time is what the machine itself had to do during an attempt (the agent tool, compilers, test runs, servers), summed over all processes; it is between 4 % and 10 % of the wall time. Per attempt, median: rails 10.1 s, express 3.2 s, kumi 2.8 s.
- **A loaded machine stretches the machine's part of an attempt and leaves the waiting for the model as it is.** So load costs a stack wall time in proportion to its machine work: most for rails, least for kumi. These wall times are therefore less favourable to rails than a quiet machine's would be, and the order of the stacks by CPU time above is the order in which a quiet machine would help them. The size of the effect is bounded: if machine work ran at half speed, rails's median attempt would be about 5.0 s shorter on a quiet machine and kumi's about 1.4 s, of medians of 103 s and 76 s.
- **How much slower machine work was** can be read from the last column but two: the harness runs each project's own build, check and tests after every attempt, nearly the same work each time, and the spread between the fastest and the slowest is mostly the machine's load (and, for a compiled stack, how much of the build the agent's last change invalidated).
- **CPU time is the number to compare stacks on for machine cost**: it does not grow with the load the way wall time does. It counts every process of the attempt, so a build on four threads for ten seconds is forty.
- Every attempt ran on the same share of the machine (the hardware threads the harness pins a run to) and inside the same quota of memory and CPU time.

## Gaps: when a provider said "not now"

An attempt that met a provider's usage or rate limit (or could not sign in) is not an attempt at the task: it is not in any table above, its time and tokens are counted nowhere, and it was made again from the start. They are listed here so that nobody takes them for failures of a stack.

| When (UTC) | Model | Cell | Kind | Try | Time lost | What the tool said | Then |
|---|---|---|---|---|---|---|---|
| 2026-12-10T16:52:07Z | claude:claude-sonnet-5-5 | accountant-role · kumi | sign-in |  | – | Not logged in · Please run /login | left out the 45 attempts of this model that were still to run |
| 2026-12-10T17:17:50Z | codex:gpt-6.2-sol | customers-page · kumi | harness |  | – | Fail: kumi: ./seed.sh failed: $ ./seed.sh bwrap: Can't find source path <repo>/target/release/kumi: No such file or directory  | went on with the next attempt |
| 2026-12-10T17:19:20Z | codex:gpt-6.2-sol | delete-line · kumi | harness |  | – | Fail: kumi: ./seed.sh failed: $ ./seed.sh bwrap: Can't find source path <repo>/target/release/kumi: No such file or directory  | went on with the next attempt |
| 2026-12-10T17:20:50Z | codex:gpt-6.2-sol | draft-only-lines · kumi | harness |  | – | Fail: kumi: ./seed.sh failed: $ ./seed.sh bwrap: Can't find source path <repo>/target/release/kumi: No such file or directory  | went on with the next attempt |
| 2026-12-10T17:22:16Z | codex:gpt-6.2-sol | due-dates · kumi | harness |  | – | Fail: kumi: ./seed.sh failed: $ ./seed.sh bwrap: Can't find source path <repo>/target/release/kumi: No such file or directory  | went on with the next attempt |
| 2026-12-10T21:41:15Z | codex:gpt-6.2-sol | customers-page · kumi | no answer | 1 | 0 s | no answer from the model: the tool ended in an error before any output | waited 300 s and tried again |
| 2026-12-10T21:46:16Z | codex:gpt-6.2-sol | customers-page · kumi | no answer | 2 | 0 s | no answer from the model: the tool ended in an error before any output | waited 300 s and tried again |
| 2026-12-10T21:51:17Z | codex:gpt-6.2-sol | customers-page · kumi | no answer | 3 | 0 s | no answer from the model: the tool ended in an error before any output | waited 900 s and tried again (nothing else is left to run) |
| 2026-12-10T22:09:46Z | codex:gpt-6.2-sol | customers-page · kumi | no answer | 1 | 0 s | no answer from the model: the tool ended in an error before any output | waited 300 s and tried again |

## What these numbers can and cannot show

Agents are not deterministic: the same model on the same task gives a different run each time. Every number above is a sample.

- **One cell of the matrix** (one task, one stack, one model) has one attempt. One attempt that solved the task is compatible with a true success rate anywhere from 21 % to 100 %; one that did not, with 0 % to 79 %. So a single cell shows that something *can* happen (this model solved this task on this stack; or fell into this trap) and nothing about how often. A 1/1 next to a 0/1 is not a difference between two stacks. Do not compare cells.
- **A stack's total for one model** pools its tasks: up to 15 attempts. With that many, two stacks have to differ by about 36 percentage points in solved attempts before the difference is more than chance (around a 50 % success rate; less is needed near 0 % or 100 %). The table gives each total's 95 % interval: when two intervals overlap, this run cannot rank the two.
- **claude:claude-sonnet-5-5**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **codex:gpt-6.2-sol**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **grok:grok-4.7-build-fast**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **antigravity:gemini-4-neon**: no two stacks can be ranked from this run: every interval overlaps the best one's.
- **All models together** (60 attempts for the stack with the most): no two stacks can be ranked. This sum mixes models and tools of different strength and is not a rate anyone will meet in practice; it is here only because it is the largest sample the run has.
- Pooling treats attempts at different tasks as draws from one success rate. They are not: a task that is hard for a stack is hard every time, and twelve tasks are a small and hand-made sample of what people ask of a web app. The true uncertainty is wider than the intervals shown, and a ranking that holds here may not hold on other tasks.
- **What one attempt per cell is good for:** finding out whether the benchmark works (it ran, the checks discriminate), which tasks nobody solves and which everybody solves, where a stack's own checks pass wrong code (a false green is a fact about that one run, and worth reading), and roughly what an attempt costs. **What it is not good for:** saying that a model is better on one stack than on another for a given task, or by how much.
- Medians of time and cost are over all attempts of a stack, solved or not, and beside them over the solved ones only. A stack that solves only the easy tasks looks fast and cheap in the second: read both next to the solved column.
- Compare stacks within one model. Models are run by different tools (what a turn is, what is cached, how a run is limited), so a difference between two models is also a difference between two tools.

Every attempt, with its transcript, its changes and the logs of the build and the checks, is in `attempts.jsonl` and `attempts/` (the second is kept where the run was made, not in the repository). `summary.json` holds the numbers of this report for charts.
