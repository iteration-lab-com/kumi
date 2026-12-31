import { Hono } from "hono";
import type { Context } from "hono";
import { html } from "hono/html";
import { streamSSE } from "hono/streaming";
import type { Database } from "bun:sqlite";

const MAX_REPLY_LEN = 2000; // bench-edit

interface Actor {
  id: number;
  role: string;
}

interface TicketListRow {
  id: number;
  subject: string;
  status: string;
  reply_count: number;
  updated_ms: number;
  customer_name: string;
}

interface TicketDetailRow {
  id: number;
  customer_id: number;
  subject: string;
  body: string;
  status: string;
  reply_count: number;
  created_ms: number;
  updated_ms: number;
  customer_name: string;
  customer_email: string;
}

interface ReplyRow {
  id: number;
  author_id: number;
  author_name: string;
  author_role: string;
  body: string;
  created_ms: number;
}

export interface DeskHooks {
  onJobQueued?: () => void;
  onReplyBroadcast?: (ticketId: number, body: string) => void;
}

export class TicketHub {
  private listeners = new Map<number, Set<(data: string) => void>>();

  subscribe(ticketId: number, fn: (data: string) => void): () => void {
    let set = this.listeners.get(ticketId);
    if (!set) {
      set = new Set();
      this.listeners.set(ticketId, set);
    }
    set.add(fn);
    return () => {
      set?.delete(fn);
      if (set && set.size === 0) this.listeners.delete(ticketId);
    };
  }

  publish(ticketId: number, body: string): void {
    const set = this.listeners.get(ticketId);
    if (!set) return;
    for (const fn of set) fn(body);
  }
}

function parseActor(c: Context): Actor | null {
  const raw = c.req.header("x-kumi-actor");
  if (!raw) return null;
  const idx = raw.indexOf(":");
  if (idx <= 0) return null;
  const idStr = raw.slice(0, idx);
  const role = raw.slice(idx + 1);
  if (!/^\d+$/.test(idStr) || !role) return null;
  const id = Number(idStr);
  if (!Number.isSafeInteger(id) || id < 1) return null;
  return { id, role };
}

function wantsHtml(c: Context): boolean {
  const accept = c.req.header("accept") ?? "";
  return accept.includes("text/html") && !accept.includes("application/json");
}

function wantsSse(c: Context): boolean {
  return (c.req.header("accept") ?? "").includes("text/event-stream");
}

function renderListPage(title: string, tickets: TicketListRow[]) {
  return html`<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>${title}</title></head>
<body>
<h1>${title}</h1>
<ul class="tickets">
${tickets.map(
  (t) =>
    html`<li id="ticket-${t.id}"><a href="/tickets/${t.id}">${t.subject}</a> <span class="status">${t.status}</span> <span class="customer">${t.customer_name}</span> <span class="replies">${t.reply_count} replies</span></li>`
)}
</ul>
</body>
</html>`;
}

function renderTicketPage(ticket: TicketDetailRow, replies: ReplyRow[]) {
  return html`<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Ticket #${ticket.id} — ${ticket.subject}</title></head>
<body>
<article class="ticket" id="ticket-${ticket.id}">
<h1>${ticket.subject}</h1>
<p class="meta">${ticket.customer_name} (${ticket.customer_email}) · ${ticket.status} · ${ticket.reply_count} replies</p>
<p class="body">${ticket.body}</p>
<section class="replies">
${replies.map(
  (r) =>
    html`<div class="reply" id="reply-${r.id}"><span class="author">${r.author_name} (${r.author_role})</span><p>${r.body}</p></div>`
)}
</section>
</article>
</body>
</html>`;
}

export function createApp(db: Database, hub: TicketHub, hooks: DeskHooks = {}): Hono {
  const app = new Hono();

  const qAgentAll = db.query<TicketListRow, [number]>(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qAgentStatus = db.query<TicketListRow, [string, number]>(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.status = ?
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qCustAll = db.query<TicketListRow, [number, number]>(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.customer_id = ?
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qCustStatus = db.query<TicketListRow, [number, string, number]>(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.customer_id = ? AND tickets.status = ?
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qTicket = db.query<TicketDetailRow, [number]>(
    `SELECT tickets.id, tickets.customer_id, tickets.subject, tickets.body, tickets.status,
            tickets.reply_count, tickets.created_ms, tickets.updated_ms,
            users.name AS customer_name, users.email AS customer_email
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.id = ?`
  );
  const qReplies = db.query<ReplyRow, [number]>(
    `SELECT replies.id, replies.author_id, users.name AS author_name, users.role AS author_role,
            replies.body, replies.created_ms
     FROM replies JOIN users ON users.id = replies.author_id
     WHERE replies.ticket_id = ?
     ORDER BY replies.id ASC`
  );
  const qSearch = db.query<TicketListRow, [string, string]>(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.subject_lower >= ? AND tickets.subject_lower < ?
     ORDER BY tickets.subject_lower ASC, tickets.id DESC LIMIT 20`
  );
  const qTicketMeta = db.query<{ id: number; customer_id: number; status: string; reply_count: number }, [number]>(
    "SELECT id, customer_id, status, reply_count FROM tickets WHERE id = ?"
  );
  const qInsertReply = db.query<{ id: number }, [number, number, string, number]>(
    "INSERT INTO replies (ticket_id, author_id, body, created_ms) VALUES (?, ?, ?, ?) RETURNING id"
  );
  const qBumpTicket = db.query("UPDATE tickets SET reply_count = reply_count + 1, updated_ms = ? WHERE id = ?");
  const qEnqueueJob = db.query("INSERT INTO desk_jobs (ticket_id, reply_id) VALUES (?, ?)");

  const addReplyTx = db.transaction(
    (ticketId: number, actor: Actor, body: string): { status: number; payload: Record<string, unknown> } => {
      const t = qTicketMeta.get(ticketId);
      if (!t || (actor.role !== "agent" && t.customer_id !== actor.id)) {
        return { status: 404, payload: { error: "not_found", message: "Not found" } };
      }
      if (t.status !== "open") {
        return { status: 409, payload: { error: "ticket_closed", message: "Ticket is closed." } };
      }
      const now = Date.now();
      const row = qInsertReply.get(ticketId, actor.id, body, now)!;
      qBumpTicket.run(now, ticketId);
      qEnqueueJob.run(ticketId, row.id);
      return { status: 200, payload: { id: ticketId, reply_id: row.id, reply_count: t.reply_count + 1 } };
    }
  );

  app.get("/ping", (c) => c.json({ ok: true }));

  app.get("/tickets", (c) => {
    const actor = parseActor(c);
    if (!actor) return c.json({ error: "unauthorized", message: "Unauthorized" }, 401);
    if (actor.role !== "customer" && actor.role !== "agent") {
      return c.json({ error: "forbidden", message: "Forbidden" }, 403);
    }
    const status = c.req.query("status");
    if (status !== undefined && status !== "" && status !== "open" && status !== "closed") {
      return c.json({ error: "invalid", message: "invalid status" }, 422);
    }
    const limitRaw = c.req.query("limit");
    let limit = 20;
    if (limitRaw !== undefined && limitRaw !== "") {
      if (!/^\d+$/.test(limitRaw)) return c.json({ error: "invalid", message: "invalid limit" }, 422);
      limit = Number(limitRaw);
      if (limit < 1 || limit > 100) return c.json({ error: "invalid", message: "limit out of range" }, 422);
    }
    const st = status === "open" || status === "closed" ? status : null;
    const tickets =
      actor.role === "agent"
        ? st
          ? qAgentStatus.all(st, limit)
          : qAgentAll.all(limit)
        : st
          ? qCustStatus.all(actor.id, st, limit)
          : qCustAll.all(actor.id, limit);
    if (wantsHtml(c)) return c.html(renderListPage("Support Inbox", tickets));
    return c.json({ tickets });
  });

  app.get("/tickets/:id", (c) => {
    const actor = parseActor(c);
    if (!actor) return c.json({ error: "unauthorized", message: "Unauthorized" }, 401);
    if (actor.role !== "customer" && actor.role !== "agent") {
      return c.json({ error: "forbidden", message: "Forbidden" }, 403);
    }
    const idRaw = c.req.param("id");
    if (!/^\d+$/.test(idRaw)) return c.json({ error: "invalid", message: "invalid id" }, 422);
    const id = Number(idRaw);
    if (id < 1) return c.json({ error: "invalid", message: "invalid id" }, 422);
    const ticket = qTicket.get(id);
    if (!ticket || (actor.role !== "agent" && ticket.customer_id !== actor.id)) {
      return c.json({ error: "not_found", message: "Not found" }, 404);
    }
    if (wantsSse(c)) {
      return streamSSE(c, async (stream) => {
        await stream.writeSSE({ event: "open", data: `ticket-${id}` });
        await new Promise<void>((resolve) => {
          const unsub = hub.subscribe(id, (msg) => {
            void stream.writeSSE({ event: "reply", data: msg });
          });
          stream.onAbort(() => {
            unsub();
            resolve();
          });
        });
      });
    }
    const replies = qReplies.all(id);
    if (wantsHtml(c)) return c.html(renderTicketPage(ticket, replies));
    return c.json({ ticket, replies });
  });

  app.get("/search", (c) => {
    const actor = parseActor(c);
    if (!actor) return c.json({ error: "unauthorized", message: "Unauthorized" }, 401);
    if (actor.role !== "agent") return c.json({ error: "forbidden", message: "Forbidden" }, 403);
    const q = (c.req.query("q") ?? "").trim();
    if (q.length < 1 || q.length > 100) {
      return c.json({ error: "invalid", message: "invalid query" }, 422);
    }
    const lo = q.toLowerCase();
    const hi = lo + "\uffff";
    const tickets = qSearch.all(lo, hi);
    if (wantsHtml(c)) return c.html(renderListPage("Search results", tickets));
    return c.json({ tickets });
  });

  app.post("/tickets/:id/replies", async (c) => {
    const actor = parseActor(c);
    if (!actor) return c.json({ error: "unauthorized", message: "Unauthorized" }, 401);
    if (actor.role !== "customer" && actor.role !== "agent") {
      return c.json({ error: "forbidden", message: "Forbidden" }, 403);
    }
    const idRaw = c.req.param("id");
    if (!/^\d+$/.test(idRaw)) return c.json({ error: "invalid", message: "invalid id" }, 422);
    const id = Number(idRaw);
    if (id < 1) return c.json({ error: "invalid", message: "invalid id" }, 422);

    let parsed: unknown;
    try {
      parsed = await c.req.json();
    } catch {
      return c.json({ error: "invalid", message: "invalid json" }, 422);
    }
    const rawBody = typeof parsed === "object" && parsed !== null ? (parsed as Record<string, unknown>).body : undefined;
    if (typeof rawBody !== "string") return c.json({ error: "invalid", message: "body must be string" }, 422);
    const body = rawBody.trim();
    if (body.length < 1 || body.length > MAX_REPLY_LEN) {
      return c.json({ error: "invalid", message: "invalid body length" }, 422);
    }

    const res = addReplyTx.immediate(id, actor, body);
    if (res.status === 200) {
      hub.publish(id, body);
      hooks.onReplyBroadcast?.(id, body);
      hooks.onJobQueued?.();
    }
    return c.json(res.payload, res.status as 200 | 404 | 409);
  });

  return app;
}
