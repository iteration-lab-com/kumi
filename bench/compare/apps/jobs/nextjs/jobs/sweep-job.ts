import { Job } from "@boringnode/queue";
import { db, nowMs } from "@/lib/db";

const CUTOFF_MS = 1_787_408_000_000; // 30 days before T0 of the seed

/** Mark the accounts last seen before the cut-off as dormant and record the run. */
export default class SweepJob extends Job<Record<string, never>> {
  static options = { name: "SweepJob" };

  async execute() {
    await db().transaction(async (trx) => {
      const marked = await trx("accounts").where({ dormant: 0 }).where("last_seen_ms", "<", CUTOFF_MS).update({ dormant: 1 });
      await trx("sweeps").insert({ ran_ms: nowMs(), marked });
    });
  }
}
