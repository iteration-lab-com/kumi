import { Job } from "@boringnode/queue";
import { nowMs, writeTransaction } from "../db.js";

/** Compute a report in one transaction: its account, the count and sum of the account's orders, the update. */
export default class ReportJob extends Job {
  static options = { name: "ReportJob" };

  constructor({ db }) {
    super();
    this.db = db;
  }

  async execute() {
    await writeTransaction(this.db, async (trx) => {
      const report = await trx("reports").where({ id: this.payload.reportId }).first("account_id");
      if (!report) return;
      const totals = await trx("orders").where({ account_id: report.account_id }).first(trx.raw("COUNT(*) AS orders"), trx.raw("COALESCE(SUM(amount), 0) AS total"));
      await trx("reports")
        .where({ id: this.payload.reportId })
        .update({ orders: totals.orders, total: totals.total, status: "done", done_ms: nowMs(), runs: trx.raw("runs + 1") });
    });
  }
}
