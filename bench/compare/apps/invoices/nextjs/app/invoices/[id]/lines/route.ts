import type { NextRequest } from "next/server";
import { invalid, notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { invoices } from "@/lib/invoices";

const MAX_DESCRIPTION = 200;
const MAX_QUANTITY = 1000;
const MAX_UNIT_PRICE = 10000000; // bench-edit

const inRange = (value: unknown, min: number, max: number): value is number => Number.isInteger(value) && (value as number) >= min && (value as number) <= max;

/** Add a line to the caller's invoice and answer with the new total. */
export async function POST(request: NextRequest, ctx: RouteContext<"/invoices/[id]/lines">) {
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const { id } = await ctx.params;
  if (!/^\d+$/.test(id)) return notFound();
  const body: unknown = await request.json().catch(() => null);
  const { description, quantity, unit_price } = (body ?? {}) as Record<string, unknown>;
  const trimmed = typeof description === "string" ? description.trim() : "";
  if (trimmed === "" || [...trimmed].length > MAX_DESCRIPTION) return invalid(`description: must be 1 to ${MAX_DESCRIPTION} characters`);
  if (!inRange(quantity, 1, MAX_QUANTITY)) return invalid(`quantity: must be from 1 to ${MAX_QUANTITY}`);
  if (!inRange(unit_price, 0, MAX_UNIT_PRICE)) return invalid(`unit_price: must be from 0 to ${MAX_UNIT_PRICE}`);
  const added = invoices().addLine(Number(id), actor, { description: trimmed, quantity, unit_price });
  return added ? Response.json(added) : notFound();
}
