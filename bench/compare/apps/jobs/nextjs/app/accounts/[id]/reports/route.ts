import type { NextRequest } from "next/server";
import ReportJob from "@/jobs/report-job";
import { notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { nowMs, writeTransaction } from "@/lib/db";
import { inTransaction } from "@/lib/queue";

/** Store a queued report of the caller's own account and queue its job, in one transaction. */
export async function POST(request: NextRequest, ctx: RouteContext<"/accounts/[id]/reports">) {
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const accountId = Number((await ctx.params).id);
  if (accountId !== actor) return notFound();
  const id = await writeTransaction(async (trx) => {
    if (!(await trx("accounts").where({ id: accountId }).first("id"))) return null;
    const [reportId] = await trx("reports").insert({ account_id: accountId, status: "queued", queued_ms: nowMs(), runs: 0 });
    await ReportJob.dispatch({ reportId }).with(inTransaction(trx));
    return reportId;
  });
  return id === null ? notFound() : Response.json({ id });
}
