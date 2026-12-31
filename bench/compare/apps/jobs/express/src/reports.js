import { nowMs, writeTransaction } from "./db.js";
import ReportJob from "./jobs/report_job.js";
import { inTransaction } from "./queue.js";

const notFound = (res) => res.status(404).json({ error: "not_found", message: "Not found." });

/** `POST /accounts/:id/reports`: store a queued report of the caller's own account and queue its job, in one transaction. */
export function request(db) {
  return async (req, res) => {
    const accountId = Number(req.params.id);
    if (accountId !== req.actorId) return notFound(res);
    const id = await writeTransaction(db, async (trx) => {
      if (!(await trx("accounts").where({ id: accountId }).first("id"))) return null;
      const [reportId] = await trx("reports").insert({ account_id: accountId, status: "queued", queued_ms: nowMs(), runs: 0 });
      await ReportJob.dispatch({ reportId }).with(inTransaction(trx));
      return reportId;
    });
    if (id === null) return notFound(res);
    res.json({ id });
  };
}

/** `GET /reports/:id`: a report of the caller's account. */
export function show(db) {
  return async (req, res) => {
    const report = await db("reports").where({ id: Number(req.params.id), account_id: req.actorId }).first("id", "status", "orders", "total");
    if (!report) return notFound(res);
    res.json(report);
  };
}
