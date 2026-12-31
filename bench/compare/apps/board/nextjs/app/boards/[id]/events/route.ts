import type { NextRequest } from "next/server";
import { notFound, unauthorized } from "@/lib/answers";
import { actorOf } from "@/lib/auth";
import { boards } from "@/lib/boards";
import { join } from "@/lib/hub";

const encoder = new TextEncoder();

/** The push connection of a board's page: server-sent events, one per change, for as long as the page is open. */
export async function GET(request: NextRequest, ctx: RouteContext<"/boards/[id]/events">) {
  if (actorOf(request.headers) === null) return unauthorized();
  const { id } = await ctx.params;
  if (!boards().exists(id)) return notFound();
  let leave = () => {};
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      // A comment, which a page ignores: Next.js sends the response's status and headers with its first bytes.
      controller.enqueue(encoder.encode(": open\n\n"));
      leave = join(Number(id), (change) => controller.enqueue(encoder.encode(`data: ${change}\n\n`)));
      // The page went away.
      request.signal.addEventListener("abort", () => {
        leave();
        controller.close();
      });
    },
    cancel: () => leave(),
  });
  return new Response(stream, { headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-cache, no-transform" } });
}
