import type { NextRequest } from "next/server";
import { notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { invoices } from "@/lib/invoices";

/** The invoice as JSON. `/invoices/:id` is rewritten to this handler when the caller asks for JSON (next.config.ts). */
export async function GET(request: NextRequest, ctx: RouteContext<"/api/invoices/[id]">) {
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const { id } = await ctx.params;
  const found = invoices().find(id, actor);
  return found ? Response.json(found) : notFound();
}
