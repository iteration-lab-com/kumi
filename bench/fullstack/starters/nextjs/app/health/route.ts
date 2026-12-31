import { db } from "@/lib/db";

// Never prerendered at build time: the answer is about the running server.
export const dynamic = "force-dynamic";

/** Says the server is up and its database opens. */
export function GET() {
  db();
  return Response.json({ ok: true });
}
