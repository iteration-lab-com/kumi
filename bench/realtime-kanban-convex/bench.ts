#!/usr/bin/env bun
/**
 * End-to-end functional + performance benchmark for the Open-Source Self-Hosted Convex Twin
 * of `SPEC.md` (Real-Time Kanban + Mini-ERP Stress Test).
 *
 * Uses the official Apache-2.0 `convex-local-backend` native binary (zero Convex Cloud account)
 * and official `convex/browser` `ConvexClient` (WebSocket live subscription) + `ConvexHttpClient`
 * on the exact same machine as Kumi's `bench.py`.
 */

import { spawn, execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { ConvexClient, ConvexHttpClient } from "convex/browser";
import { anyApi } from "convex/server";

const INSTANCE_NAME = "kanban-bench";
const INSTANCE_SECRET = "4361726e697461732c206c69746572616c6c79206d65616e696e6720226c6974";

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      if (!addr || typeof addr === "string") {
        srv.close();
        reject(new Error("failed to get free port"));
        return;
      }
      const p = addr.port;
      srv.close(() => resolve(p));
    });
  });
}

function rssMb(pid: number): number {
  try {
    const status = fs.readFileSync(`/proc/${pid}/status`, "utf8");
    const m = /^VmRSS:\s+(\d+)\s+kB/m.exec(status);
    if (m?.[1]) return Number(m[1]) / 1024;
  } catch {
    // ignore
  }
  return 0;
}

function pct(vals: number[], p: number): number {
  const s = [...vals].sort((a, b) => a - b);
  const idx = Math.min(s.length - 1, Math.max(0, Math.ceil(s.length * p) - 1));
  return s[idx] ?? 0;
}

function median(vals: number[]): number {
  const s = [...vals].sort((a, b) => a - b);
  const mid = Math.floor(s.length / 2);
  return s.length % 2 === 1 ? s[mid]! : ((s[mid - 1]! + s[mid]!) / 2);
}

async function waitHealthy(url: string, proc: ReturnType<typeof spawn>, timeoutMs = 15000): Promise<number> {
  const t0 = performance.now();
  while (performance.now() - t0 < timeoutMs) {
    if (proc.exitCode !== null) {
      throw new Error(`convex-local-backend exited early (${proc.exitCode})`);
    }
    try {
      const res = await fetch(`${url}/version`);
      if (res.ok) return performance.now() - t0;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 10));
  }
  throw new Error(`convex-local-backend did not become healthy at ${url}`);
}

async function startBackend(binPath: string, dbPath: string, storageDir: string, port: number, sitePort: number) {
  const t0 = performance.now();
  const proc = spawn(
    binPath,
    [
      "--interface",
      "127.0.0.1",
      "--port",
      String(port),
      "--site-proxy-port",
      String(sitePort),
      "--instance-name",
      INSTANCE_NAME,
      "--instance-secret",
      INSTANCE_SECRET,
      "--local-storage",
      storageDir,
      dbPath,
    ],
    {
      stdio: ["ignore", "ignore", "ignore"],
    },
  );
  const url = `http://127.0.0.1:${port}`;
  await waitHealthy(url, proc);
  return { proc, url, coldMs: performance.now() - t0 };
}

async function main() {
  const appDir = path.dirname(new URL(import.meta.url).pathname);
  const defaultBin = path.join(process.env.TMPDIR ?? "/tmp", "convex-bench", "convex-local-backend");
  const binPath = process.env.CONVEX_BACKEND_BIN || defaultBin;
  if (!fs.existsSync(binPath)) {
    throw new Error(`Missing convex-local-backend binary at ${binPath}. Set CONVEX_BACKEND_BIN.`);
  }

  const binMb = fs.statSync(binPath).size / (1024 * 1024);

  // Generate local admin key for deploy
  const adminKey = execFileSync(
    binPath,
    ["keygen", "admin-key", "--instance-name", INSTANCE_NAME, "--instance-secret", INSTANCE_SECRET],
    { encoding: "utf8" },
  ).trim();

  // 1. Measure cold start (median of 5)
  const coldStarts: number[] = [];
  const coldTmp = fs.mkdtempSync(path.join(os.tmpdir(), "convex-cold-"));
  try {
    for (let i = 0; i < 5; i++) {
      const p1 = await freePort();
      const p2 = await freePort();
      const sDir = path.join(coldTmp, `s-${i}`);
      fs.mkdirSync(sDir, { recursive: true });
      const { proc, coldMs } = await startBackend(binPath, path.join(coldTmp, `cold-${i}.sqlite3`), sDir, p1, p2);
      coldStarts.push(coldMs);
      proc.kill("SIGTERM");
      await new Promise((r) => proc.once("exit", r));
    }
  } finally {
    fs.rmSync(coldTmp, { recursive: true, force: true });
  }
  const coldMedian = median(coldStarts);

  // 2. Start main benchmark instance & push functions locally (zero Convex Cloud account)
  const mainTmp = fs.mkdtempSync(path.join(os.tmpdir(), "convex-main-"));
  const port = await freePort();
  const sitePort = await freePort();
  const storageDir = path.join(mainTmp, "storage");
  fs.mkdirSync(storageDir, { recursive: true });
  const { proc, url } = await startBackend(
    binPath,
    path.join(mainTmp, "bench.sqlite3"),
    storageDir,
    port,
    sitePort,
  );

  let wsClient: ConvexClient | null = null;
  try {
    const tDeploy0 = performance.now();
    console.error("[bench] deploying convex functions locally...");
    execFileSync(
      "bunx",
      ["convex", "deploy", "--url", url, "--admin-key", adminKey, "--typecheck", "disable", "--yes"],
      { cwd: appDir, stdio: "inherit", env: { ...process.env, CONVEX_SELF_HOSTED_URL: url, CONVEX_SELF_HOSTED_ADMIN_KEY: adminKey } },
    );
    const deployMs = performance.now() - tDeploy0;
    console.error(`[bench] deployed in ${deployMs.toFixed(0)}ms`);

    await new Promise((r) => setTimeout(r, 150));
    const idleRss = rssMb(proc.pid!);

    const http = new ConvexHttpClient(url);
    const boot = (await http.mutation(anyApi.kanban.bootstrapStarter, {})) as {
      boardId: string;
      columnIds: string[];
      firstCardId: string;
    };

    // 3. Functional RBAC + Multi-tenant + 409 Conflict checks
    const expectErrorCode = async (fn: () => Promise<unknown>, code: number, label: string) => {
      try {
        await fn();
        throw new Error(`${label}: expected error ${code}, but succeeded`);
      } catch (err: any) {
        const got = err?.data?.code;
        if (got !== code) {
          throw new Error(`${label}: expected code ${code}, got ${got} (${err?.message})`);
        }
      }
    };

    await expectErrorCode(
      () =>
        http.mutation(anyApi.kanban.createCard, {
          email: "clara@acme.test",
          boardId: boot.boardId,
          columnId: boot.columnIds[0],
          title: "Denied",
        }),
      403,
      "viewer create",
    );
    await expectErrorCode(
      () =>
        http.query(anyApi.kanban.searchCards, {
          email: "devon@globex.test",
          boardId: boot.boardId,
          q: "VAT",
        }),
      404,
      "cross-tenant search",
    );
    await expectErrorCode(
      () =>
        http.mutation(anyApi.kanban.deleteCard, {
          email: "bo@acme.test",
          cardId: boot.firstCardId,
        }),
      403,
      "member delete",
    );
    await expectErrorCode(
      () =>
        http.mutation(anyApi.kanban.updateCard, {
          email: "ada@acme.test",
          cardId: boot.firstCardId,
          title: "Stale v99",
          priority: "high",
          expectedVersion: 99,
        }),
      409,
      "409 conflict",
    );

    // 4. Open real WebSocket subscription as Window B (bo@acme.test)
    console.error("[bench] opening WebSocket subscription (Window B)...");
    wsClient = new ConvexClient(url);
    let latestObservedVersion = 0;
    let initialSnapDone = false;
    const versionWaiters = new Map<number, (ts: number) => void>();

    const unsubscribe = wsClient.onUpdate(
      anyApi.kanban.getBoard,
      { email: "bo@acme.test", boardId: boot.boardId, limitPerCol: 25 },
      (val: any) => {
        if (!initialSnapDone) {
          initialSnapDone = true;
          console.error(`[bench] WS connected & received initial board snapshot (${val?.totalCards} cards)`);
        }
        const v = Number(val?.board?.latestVersion ?? 0);
        if (v > latestObservedVersion) {
          latestObservedVersion = v;
          const now = performance.now();
          for (const [wantV, resolve] of versionWaiters.entries()) {
            if (v >= wantV) {
              versionWaiters.delete(wantV);
              resolve(now);
            }
          }
        }
      },
    );

    // Wait for initial WS subscription snapshot to settle
    await new Promise((r) => setTimeout(r, 400));

    const waitForWsVersion = (targetV: number, timeoutMs = 5000): Promise<number> => {
      if (latestObservedVersion >= targetV) return Promise.resolve(performance.now());
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          versionWaiters.delete(targetV);
          reject(new Error(`Timed out waiting for WS push v${targetV}`));
        }, timeoutMs);
        versionWaiters.set(targetV, (ts) => {
          clearTimeout(timer);
          resolve(ts);
        });
      });
    };

    // 5. Baseline 16-card board: 25 atomic moves (full sibling re-index + audit + scheduled job) + WS sync
    console.error("[bench] running 25 16-card atomic moves + WS sync...");
    let ver = 1;
    const smallWriteMs: number[] = [];
    const smallWsMs: number[] = [];
    for (let i = 0; i < 25; i++) {
      const targetCol = boot.columnIds[(i + 1) % 4]!;
      const nextV = ver + 1;
      const wsPromise = waitForWsVersion(nextV);
      const tSend = performance.now();
      const res = (await http.mutation(anyApi.kanban.moveCard, {
        email: "ada@acme.test",
        cardId: boot.firstCardId,
        targetColumnId: targetCol,
        targetPosition: 0,
        expectedVersion: ver,
        clientSentAt: Date.now(),
        reindexMode: "full",
      })) as { version: number; reindexed: number };
      smallWriteMs.push(performance.now() - tSend);
      ver = res.version;
      const tRecv = await wsPromise;
      smallWsMs.push(tRecv - tSend);
      await new Promise((r) => setTimeout(r, 25));
    }
    console.error(`[bench] 16-card moves done (write p50=${pct(smallWriteMs, 0.5).toFixed(2)}ms, ws p50=${pct(smallWsMs, 0.5).toFixed(2)}ms)`);

    // 6. Bulk seed 10,000 ERP cards + search index (20 x 500-card idiomatic Convex batches)
    console.error("[bench] seeding 10,000 cards (20 x 500 batches)...");
    const tSeed0 = performance.now();
    for (let b = 0; b < 20; b++) {
      await http.mutation(anyApi.kanban.seedBatch, {
        email: "ada@acme.test",
        boardId: boot.boardId,
        offset: b * 500,
        count: 500,
        clientSentAt: Date.now(),
      });
    }
    const seedMs = performance.now() - tSeed0;
    console.error(`[bench] seeded 10,000 cards in ${seedMs.toFixed(1)}ms`);
    await new Promise((r) => setTimeout(r, 250));

    // Verify total count
    const boardSnap = (await http.query(anyApi.kanban.getBoard, {
      email: "ada@acme.test",
      boardId: boot.boardId,
      limitPerCol: 25,
    })) as { totalCards: number; recentDispatches: Array<{ status: string }> };
    if (boardSnap.totalCards < 10016) {
      throw new Error(`Expected >= 10016 cards, got ${boardSnap.totalCards}`);
    }

    // 7. Read benchmarks over 10,016 cards
    console.error("[bench] running 100 board reads + 200 FTS search queries over 10,016 cards...");
    const boardReadMs: number[] = [];
    for (let i = 0; i < 100; i++) {
      const t0 = performance.now();
      await http.query(anyApi.kanban.getBoard, {
        email: "ada@acme.test",
        boardId: boot.boardId,
        limitPerCol: 25,
      });
      boardReadMs.push(performance.now() - t0);
    }

    const ftsReadMs: number[] = [];
    for (let i = 0; i < 200; i++) {
      const t0 = performance.now();
      const sres = (await http.query(anyApi.kanban.searchCards, {
        email: "ada@acme.test",
        boardId: boot.boardId,
        q: "Nordic VAT",
        priority: "urgent",
        limit: 25,
      })) as { count: number };
      ftsReadMs.push(performance.now() - t0);
      if (sres.count < 10) {
        throw new Error(`Expected >= 10 search results, got ${sres.count}`);
      }
    }

    const ftsUncachedMs: number[] = [];
    for (let i = 0; i < 100; i++) {
      const t0 = performance.now();
      const sres = (await http.query(anyApi.kanban.searchCards, {
        email: "ada@acme.test",
        boardId: boot.boardId,
        q: `ERP-${10001 + i * 7} Nordic`,
        limit: 25,
      })) as { count: number };
      ftsUncachedMs.push(performance.now() - t0);
      if (sres.count < 1) {
        throw new Error(`Expected >= 1 uncached search result, got ${sres.count}`);
      }
    }
    console.error(`[bench] 10k reads done (board p50=${pct(boardReadMs, 0.5).toFixed(2)}ms, search-cached p50=${pct(ftsReadMs, 0.5).toFixed(2)}ms, search-uncached p50=${pct(ftsUncachedMs, 0.5).toFixed(2)}ms)`);

    // 8a. Test exact SPEC.md full sibling re-index on 10,016-card board (~5,000 sibling rows in 1 tx)
    console.error("[bench] testing 10k full sibling re-index move + 25 fractional O(1) moves...");
    let full10kResult = "";
    try {
      const t0 = performance.now();
      const rFull = (await http.mutation(anyApi.kanban.moveCard, {
        email: "ada@acme.test",
        cardId: boot.firstCardId,
        targetColumnId: boot.columnIds[2]!,
        targetPosition: 0,
        expectedVersion: ver,
        clientSentAt: Date.now(),
        reindexMode: "full",
      })) as { version: number; reindexed: number };
      const fullMs = performance.now() - t0;
      ver = rFull.version;
      full10kResult = `${fullMs.toFixed(1)} ms (reindexed ${rFull.reindexed} rows)`;
    } catch (err: any) {
      full10kResult = `FAILED (${String(err?.message ?? err).slice(0, 120)})`;
    }

    // 8b. Idiomatic Convex O(1) fractional move + 2-window WebSocket push sync on 10,016-card board (25 iterations)
    const fracWriteMs: number[] = [];
    const fracWsMs: number[] = [];
    for (let i = 0; i < 25; i++) {
      const targetCol = boot.columnIds[(i + 3) % 4]!;
      const nextV = ver + 1;
      const wsPromise = waitForWsVersion(nextV);
      const tSend = performance.now();
      const res = (await http.mutation(anyApi.kanban.moveCard, {
        email: "ada@acme.test",
        cardId: boot.firstCardId,
        targetColumnId: targetCol,
        targetPosition: 0,
        expectedVersion: ver,
        clientSentAt: Date.now(),
        reindexMode: "fractional",
      })) as { version: number; reindexed: number };
      fracWriteMs.push(performance.now() - tSend);
      ver = res.version;
      const tRecv = await wsPromise;
      fracWsMs.push(tRecv - tSend);
      await new Promise((r) => setTimeout(r, 25));
    }

    // Verify scheduled background jobs delivered
    await new Promise((r) => setTimeout(r, 300));
    const finalBoard = (await http.query(anyApi.kanban.getBoard, {
      email: "ada@acme.test",
      boardId: boot.boardId,
      limitPerCol: 25,
    })) as { recentDispatches: Array<{ status: string }> };
    const deliveredJobs = finalBoard.recentDispatches.filter((d) => d.status === "delivered").length;
    if (deliveredJobs === 0) {
      throw new Error("Expected scheduled background jobs in webhookDispatches");
    }

    const loadedRss = rssMb(proc.pid!);
    unsubscribe();

    const summary = {
      engine: "Self-Hosted Convex (open-source convex-local-backend)",
      binary_mb: Number(binMb.toFixed(2)),
      cold_start_ms: Number(coldMedian.toFixed(1)),
      deploy_push_ms: Number(deployMs.toFixed(0)),
      idle_rss_mb: Number(idleRss.toFixed(1)),
      loaded_rss_mb: Number(loadedRss.toFixed(1)),
      total_cards: boardSnap.totalCards,
      small_write_p50_ms: Number(pct(smallWriteMs, 0.5).toFixed(2)),
      small_write_p95_ms: Number(pct(smallWriteMs, 0.95).toFixed(2)),
      small_write_p99_ms: Number(pct(smallWriteMs, 0.99).toFixed(2)),
      small_ws_p50_ms: Number(pct(smallWsMs, 0.5).toFixed(2)),
      small_ws_p95_ms: Number(pct(smallWsMs, 0.95).toFixed(2)),
      small_ws_p99_ms: Number(pct(smallWsMs, 0.99).toFixed(2)),
      seed_10k_ms: Number(seedMs.toFixed(1)),
      board_read_10k_p50_ms: Number(pct(boardReadMs, 0.5).toFixed(2)),
      board_read_10k_p95_ms: Number(pct(boardReadMs, 0.95).toFixed(2)),
      board_read_10k_p99_ms: Number(pct(boardReadMs, 0.99).toFixed(2)),
      fts_10k_p50_ms: Number(pct(ftsReadMs, 0.5).toFixed(2)),
      fts_10k_p95_ms: Number(pct(ftsReadMs, 0.95).toFixed(2)),
      fts_10k_p99_ms: Number(pct(ftsReadMs, 0.99).toFixed(2)),
      fts_uncached_10k_p50_ms: Number(pct(ftsUncachedMs, 0.5).toFixed(2)),
      fts_uncached_10k_p95_ms: Number(pct(ftsUncachedMs, 0.95).toFixed(2)),
      full_10k_reindex_result: full10kResult,
      frac_10k_write_p50_ms: Number(pct(fracWriteMs, 0.5).toFixed(2)),
      frac_10k_write_p95_ms: Number(pct(fracWriteMs, 0.95).toFixed(2)),
      frac_10k_ws_p50_ms: Number(pct(fracWsMs, 0.5).toFixed(2)),
      frac_10k_ws_p95_ms: Number(pct(fracWsMs, 0.95).toFixed(2)),
      rbac_pass: true,
      conflict_409_pass: true,
      scheduled_jobs_delivered: deliveredJobs,
    };

    console.log("\n=== Self-Hosted Convex Real-Time Kanban + Mini-ERP Benchmark Scorecard ===");
    console.log(JSON.stringify(summary, null, 2));
  } finally {
    if (wsClient) {
      await wsClient.close().catch(() => {});
    }
    proc.kill("SIGTERM");
    await new Promise((r) => proc.once("exit", r));
    fs.rmSync(mainTmp, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error("BENCH FAILED:", err);
  process.exit(1);
});
