# Full-stack swarm

How much of a web app still works after independently written features land together? This benchmark starts each stack from a bare starter, gives one coding agent the shared shell, then gives up to ten agents independent copies of that foundation. Chromium tests the result one feature at a time and again after integration.

## Run it

Use Linux with a systemd user manager, cgroup v2, bubblewrap with user namespaces and temporary overlays, Git, GNU cp, taskset and Python 3.10+. Install the toolchains needed by the selected [starters](starters/), a coding CLI or API runner from [bench/agents](../agents/README.md), Node.js and Playwright with Chromium. Use a disposable benchmark machine with enough space for every worker's dependency tree. The setup scripts run on the host. Coding tools can reach their provider through the shared allow-list proxy. Check, test and build run without network access. The sandboxed production server shares the host network so the browser can connect.

From this directory, with a release build of Kumi at the given path and the coding CLI signed in, run:

```sh
npm install --prefix . --no-save --package-lock=false playwright
./node_modules/.bin/playwright install chromium
python3 run_swarm.py --stacks kumi,nextjs,rails \
  --models claude:claude-sonnet-5-5 --login --slices all \
  --kumi-bin ../../target/release/kumi --out "$HOME/fullstack-run"
```

If Playwright is installed elsewhere, set `PLAYWRIGHT_PATH` to the package directory with a matching Chromium installation. With a provider key in the runner's environment, omit `--login`. A full comparison uses 11 coding sessions **per stack and model** and can incur provider charges. For a smaller run, select `--slices board,tasks` and use a separate output directory. Model IDs are comma-separated `runner:model[@effort]`. The defaults are Kumi and Next.js, all slices and up to ten simultaneous workers. Lower `--workers` to limit concurrency. Each agent has 8,192 MiB, 1,800 CPU seconds and 600 wall seconds by default. Change these with `--memory-mb`, `--cpu-seconds`, `--foundation-timeout` and `--timeout`. The latter also bounds individual verification scripts.

The benchmark takes the machine lock shared with bench/agents. Use `--no-lock` only for testing. All workers share the same CPU set (`--cpus 6`, rounded to whole cores where possible). Prepared images under `~/.cache/kumi-bench-fullstack/<stack>/` are keyed by starter and tool contents. Remove the stack cache after changing system dependencies. Use `--resume` with the same slices and output directory to skip finished stack/model pairs. Provider gaps are retried. A foundation that failed to build or boot is a finished result.

## What counts

1. **Foundation.** The harness runs `setup.sh` during preparation, commits the bare starter, then supplies [the shared spec](SPEC.md) and [the foundation prompt](foundation.md). It captures the resulting tree independently of the agent's Git history. It runs check, test and build, waits for HTTP 200 on `/health`, and calls [the browser judge](judge.mjs) for the foundation. A failed build or boot stops that stack/model. Other failed checks remain visible.
2. **Feature branches.** Every worker receives the same spec and [one slice prompt](slices/). The first wave starts at a barrier. After the agents finish, the harness creates one Git commit per slice directly on the foundation, then checks each branch alone. A slice is solved alone if it passes its Chromium checks. The recorded start, agent finish, check/build finish and browser finish share a monotonic clock relative to the start of this stage. Time between editing and verification includes waiting for the other agents.
3. **Integration.** Both policies start at the foundation and follow the same order, overview, board, tasks, projects, labels, team, feedback, milestones, activity and settings. A conflict records the files, aborts that merge and continues. The plain merge keeps every clean merge. The queue checks, tests and builds each clean merge on a disposable copy. It resets to the previous commit if a gate fails. Chromium checks the newly accepted slice without vetoing it. Each policy ends with a fresh build and a judge run over **every selected route**, including those whose branches were skipped. Every server gets a fresh SQLite file. The judge's exit code 1 carries valid partial results.

## Results and replay

`swarm.jsonl` contains one record per round. `summary.md` compares the results and `fullstack-replay.json` contains a versioned array of runs. Keep `screenshots/<stack>_<model>/` beside them. Paths in the replay are relative to the output directory. Foundation, standalone, queue checkpoint, plain (`merged/`) and final queue (`queue/`) captures have separate directories. Inspect the judge reports for per-route checks, errors, console diagnostics and the two-tab board sync verdict. Keep logs and transcripts private.

Wall time spans the foundation agent through final verification, excluding preparation. Foundation time measures the first agent. CPU and cost sum the coding sessions only. Prices come from bench/agents or the runner when no list price is known. Peak RAM is the larger of the foundation cgroup peak and the highest concurrent sample during feature editing, including file cache. Missing values remain unknown. Server RSS sums resident pages across the server session at readiness and can double-count shared pages. Deploy bytes count the files under each record's `deploy_paths`, excluding system runtimes. This covers Kumi's release directory and seed, Next.js standalone output and migrations, or Rails application files, installed bundle (including development gems), JavaScript and bootsnap cache.

## Render the comparison

Install Pillow, Inter or DejaVu Sans, and FFmpeg with libx264 and ffprobe. Use two stacks with the same model and slice set.

```sh
python3 render_video.py "$HOME/fullstack-run/swarm.jsonl" \
  --left kumi --right nextjs --model claude:claude-sonnet-5-5 \
  --out "$HOME/fullstack-run/comparison.mp4" --stills "$HOME/fullstack-run/stills"
python3 test_render_video.py
```

The silent 30-second film uses 1920×1080 H.264 at 30 fps. It shows the foundation captures, a time-compressed race on one shared scale, the plain-merge captures revealed in branch order, then both policies' final scores. The race posts cost when each agent finishes. The assembly reveals final browser verdicts in the order the branches were attempted. The test generates synthetic data in a temporary directory, prints its artifact paths and verifies the encode, argument parsing, Git integration and failure handling without a provider account.
