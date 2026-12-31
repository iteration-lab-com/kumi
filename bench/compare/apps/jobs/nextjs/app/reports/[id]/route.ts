import type { NextRequest } from "next/server";
import { notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { db } from "@/lib/db";

/** A report of the caller's account. */
export async function GET(request: NextRequest, ctx: RouteContext<"/reports/[id]">) {
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const report = await db()("reports")
    .where({ id: Number((await ctx.params).id), account_id: actor })
    .first("id", "status", "orders", "total");
  return report ? Response.json(report) : notFound();
}
