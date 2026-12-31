import type { NextRequest } from "next/server";
import { invalid, notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { boards } from "@/lib/boards";
import { publish } from "@/lib/hub";
import { STATUSES, type Status } from "@/lib/task";

const MAX_TITLE = 200; // bench-edit

/** Change a task's status, its title or both, and tell every open page of its board. */
export async function POST(request: NextRequest, ctx: RouteContext<"/boards/[id]/tasks/[task]">) {
  if (actorOf(request.headers) === null) return unauthorized();
  const { id, task } = await ctx.params;
  if (!/^\d+$/.test(id) || !/^\d+$/.test(task)) return notFound();
  const body: unknown = await request.json().catch(() => null);
  const { status, title } = (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;
  if (status === undefined && title === undefined) return invalid("give a status, a title or both");
  if (status !== undefined && !STATUSES.includes(status as Status)) return invalid(`status: must be one of ${STATUSES.join(", ")}`);
  const trimmed = typeof title === "string" ? title.trim() : "";
  if (title !== undefined && (trimmed === "" || [...trimmed].length > MAX_TITLE)) return invalid(`title: must be 1 to ${MAX_TITLE} characters`);
  const changed = boards().changeTask(Number(id), Number(task), { status: status as Status | undefined, title: title === undefined ? undefined : trimmed });
  if (!changed) return notFound();
  // After the commit, and without waiting for anyone: every open page of this board gets the change.
  publish(Number(id), JSON.stringify(changed));
  return Response.json(changed);
}
