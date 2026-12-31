import type { NextRequest } from "next/server";
import { notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { boards } from "@/lib/boards";

/** The board as JSON. `/boards/:id` is rewritten to this handler when the caller asks for JSON (next.config.ts). */
export async function GET(request: NextRequest, ctx: RouteContext<"/api/boards/[id]">) {
  if (actorOf(request.headers) === null) return unauthorized();
  const found = boards().find((await ctx.params).id);
  return found ? Response.json(found) : notFound();
}
