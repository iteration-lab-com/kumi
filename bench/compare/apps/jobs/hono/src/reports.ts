import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { type Env, requireActor } from "./auth";
import { nowMs } from "./db";
import { DURABLE, type Queues } from "./jobs";

type Report = { id: number; status: string; orders: number | null; total: number | null };

export function reports(db: Database, queues: Queues) {
  const app = new Hono<Env>();
  app.use(requireActor);

  const account = db.query<{ id: number }, [number]>("SELECT id FROM accounts WHERE id = ?1");
  const insert = db.query<{ id: number }, [number, number]>("INSERT INTO reports (account_id, status, queued_ms, runs) VALUES (?1, 'queued', ?2, 0) RETURNING id");
  const find = db.query<Report, [number, number]>("SELECT id, status, orders, total FROM reports WHERE id = ?1 AND account_id = ?2");
  const create = db.transaction((accountId: number) => (account.get(accountId) ? insert.get(accountId, nowMs())!.id : null));

  // `POST /accounts/:id/reports`: store a queued report of the caller's own account, then queue its job.
  app.post("/accounts/:id{[0-9]+}/reports", async (c) => {
    const accountId = Number(c.req.param("id"));
    const id = accountId === c.var.actor ? create.immediate(accountId) : null;
    if (id === null) return c.notFound();
    await queues.reports.add("report", { reportId: id }, DURABLE);
    return c.json({ id });
  });

  // `GET /reports/:id`: a report of the caller's account.
  app.get("/reports/:id{[0-9]+}", (c) => {
    const report = find.get(Number(c.req.param("id")), c.var.actor);
    return report ? c.json(report) : c.notFound();
  });
  return app;
}
