import type { NextRequest } from "next/server";
import { invalid, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { invoices } from "@/lib/invoices";

/** The caller's newest invoices. */
export function GET(request: NextRequest) {
  const actor = actorOf(request.headers);
  if (actor === null) return unauthorized();
  const limit = request.nextUrl.searchParams.get("limit") ?? "20";
  if (!/^\d+$/.test(limit) || Number(limit) < 1 || Number(limit) > 100) return invalid("limit: must be from 1 to 100");
  return Response.json({ invoices: invoices().list(actor, Number(limit)) });
}
