const path = require("node:path");
const express = require("express");

const MAX_REPLY_LEN = 2000; // bench-edit

class TicketHub {
  constructor() {
    this.listeners = new Map();
  }

  subscribe(ticketId, fn) {
    let set = this.listeners.get(ticketId);
    if (!set) {
      set = new Set();
      this.listeners.set(ticketId, set);
    }
    set.add(fn);
    return () => {
      set.delete(fn);
      if (set.size === 0) this.listeners.delete(ticketId);
    };
  }

  publish(ticketId, body) {
    const set = this.listeners.get(ticketId);
    if (!set) return;
    for (const fn of set) fn(body);
  }
}

function parseActor(req) {
  const raw = req.get("x-kumi-actor");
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

function wantsHtml(req) {
  const accept = req.get("accept") || "";
  return accept.includes("text/html") && !accept.includes("application/json");
}

function wantsSse(req) {
  return (req.get("accept") || "").includes("text/event-stream");
}

function createApp(db, hub, hooks = {}) {
  const app = express();
  app.disable("x-powered-by");
  app.set("view engine", "ejs");
  app.set("views", path.join(__dirname, "..", "views"));
  app.use(express.json());

  const qAgentAll = db.prepare(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qAgentStatus = db.prepare(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.status = ?
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qCustAll = db.prepare(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.customer_id = ?
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qCustStatus = db.prepare(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.customer_id = ? AND tickets.status = ?
     ORDER BY tickets.updated_ms DESC, tickets.id DESC LIMIT ?`
  );
  const qTicket = db.prepare(
    `SELECT tickets.id, tickets.customer_id, tickets.subject, tickets.body, tickets.status,
            tickets.reply_count, tickets.created_ms, tickets.updated_ms,
            users.name AS customer_name, users.email AS customer_email
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.id = ?`
  );
  const qReplies = db.prepare(
    `SELECT replies.id, replies.author_id, users.name AS author_name, users.role AS author_role,
            replies.body, replies.created_ms
     FROM replies JOIN users ON users.id = replies.author_id
     WHERE replies.ticket_id = ?
     ORDER BY replies.id ASC`
  );
  const qSearch = db.prepare(
    `SELECT tickets.id, tickets.subject, tickets.status, tickets.reply_count, tickets.updated_ms, users.name AS customer_name
     FROM tickets JOIN users ON users.id = tickets.customer_id
     WHERE tickets.subject_lower >= ? AND tickets.subject_lower < ?
     ORDER BY tickets.subject_lower ASC, tickets.id DESC LIMIT 20`
  );
  const qTicketMeta = db.prepare("SELECT id, customer_id, status, reply_count FROM tickets WHERE id = ?");
  const qInsertReply = db.prepare(
    "INSERT INTO replies (ticket_id, author_id, body, created_ms) VALUES (?, ?, ?, ?) RETURNING id"
  );
  const qBumpTicket = db.prepare("UPDATE tickets SET reply_count = reply_count + 1, updated_ms = ? WHERE id = ?");
  const qEnqueueJob = db.prepare("INSERT INTO desk_jobs (ticket_id, reply_id) VALUES (?, ?)");

  const addReplyTx = db.transaction((ticketId, actor, body) => {
    const t = qTicketMeta.get(ticketId);
    if (!t || (actor.role !== "agent" && t.customer_id !== actor.id)) {
      return { status: 404, payload: { error: "not_found", message: "Not found" } };
    }
    if (t.status !== "open") {
      return { status: 409, payload: { error: "ticket_closed", message: "Ticket is closed." } };
    }
    const now = Date.now();
    const row = qInsertReply.get(ticketId, actor.id, body, now);
    qBumpTicket.run(now, ticketId);
    qEnqueueJob.run(ticketId, row.id);
    return { status: 200, payload: { id: ticketId, reply_id: row.id, reply_count: t.reply_count + 1 } };
  });

  app.get("/ping", (_req, res) => {
    res.json({ ok: true });
  });

  app.get("/tickets", (req, res) => {
    const actor = parseActor(req);
    if (!actor) return res.status(401).json({ error: "unauthorized", message: "Unauthorized" });
    if (actor.role !== "customer" && actor.role !== "agent") {
      return res.status(403).json({ error: "forbidden", message: "Forbidden" });
    }
    const status = req.query.status;
    if (status !== undefined && status !== "" && status !== "open" && status !== "closed") {
      return res.status(422).json({ error: "invalid", message: "invalid status" });
    }
    const limitRaw = req.query.limit;
    let limit = 20;
    if (limitRaw !== undefined && limitRaw !== "") {
      if (typeof limitRaw !== "string" || !/^\d+$/.test(limitRaw)) {
        return res.status(422).json({ error: "invalid", message: "invalid limit" });
      }
      limit = Number(limitRaw);
      if (limit < 1 || limit > 100) {
        return res.status(422).json({ error: "invalid", message: "limit out of range" });
      }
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
    if (wantsHtml(req)) return res.render("list", { title: "Support Inbox", tickets });
    return res.json({ tickets });
  });

  app.get("/tickets/:id", (req, res) => {
    const actor = parseActor(req);
    if (!actor) return res.status(401).json({ error: "unauthorized", message: "Unauthorized" });
    if (actor.role !== "customer" && actor.role !== "agent") {
      return res.status(403).json({ error: "forbidden", message: "Forbidden" });
    }
    const idRaw = req.params.id;
    if (!/^\d+$/.test(idRaw)) return res.status(422).json({ error: "invalid", message: "invalid id" });
    const id = Number(idRaw);
    if (id < 1) return res.status(422).json({ error: "invalid", message: "invalid id" });
    const ticket = qTicket.get(id);
    if (!ticket || (actor.role !== "agent" && ticket.customer_id !== actor.id)) {
      return res.status(404).json({ error: "not_found", message: "Not found" });
    }
    if (wantsSse(req)) {
      res.setHeader("Content-Type", "text/event-stream");
      res.setHeader("Cache-Control", "no-cache");
      res.setHeader("Connection", "keep-alive");
      res.flushHeaders();
      res.write(`event: open\ndata: ticket-${id}\n\n`);
      const unsub = hub.subscribe(id, (msg) => {
        res.write(`event: reply\ndata: ${msg.replace(/\r?\n/g, " ")}\n\n`);
      });
      req.on("close", () => unsub());
      return;
    }
    const replies = qReplies.all(id);
    if (wantsHtml(req)) return res.render("ticket", { ticket, replies });
    return res.json({ ticket, replies });
  });

  app.get("/search", (req, res) => {
    const actor = parseActor(req);
    if (!actor) return res.status(401).json({ error: "unauthorized", message: "Unauthorized" });
    if (actor.role !== "agent") return res.status(403).json({ error: "forbidden", message: "Forbidden" });
    const raw = typeof req.query.q === "string" ? req.query.q.trim() : "";
    if (raw.length < 1 || raw.length > 100) {
      return res.status(422).json({ error: "invalid", message: "invalid query" });
    }
    const lo = raw.toLowerCase();
    const hi = lo + "\uffff";
    const tickets = qSearch.all(lo, hi);
    if (wantsHtml(req)) return res.render("list", { title: "Search results", tickets });
    return res.json({ tickets });
  });

  app.post("/tickets/:id/replies", (req, res) => {
    const actor = parseActor(req);
    if (!actor) return res.status(401).json({ error: "unauthorized", message: "Unauthorized" });
    if (actor.role !== "customer" && actor.role !== "agent") {
      return res.status(403).json({ error: "forbidden", message: "Forbidden" });
    }
    const idRaw = req.params.id;
    if (!/^\d+$/.test(idRaw)) return res.status(422).json({ error: "invalid", message: "invalid id" });
    const id = Number(idRaw);
    if (id < 1) return res.status(422).json({ error: "invalid", message: "invalid id" });
    const rawBody = req.body && typeof req.body === "object" ? req.body.body : undefined;
    if (typeof rawBody !== "string") return res.status(422).json({ error: "invalid", message: "body must be string" });
    const body = rawBody.trim();
    if (body.length < 1 || body.length > MAX_REPLY_LEN) {
      return res.status(422).json({ error: "invalid", message: "invalid body length" });
    }
    const out = addReplyTx.immediate(id, actor, body);
    if (out.status === 200) {
      hub.publish(id, body);
      if (hooks.onJobQueued) hooks.onJobQueued();
    }
    return res.status(out.status).json(out.payload);
  });

  app.use((err, _req, res, _next) => {
    if (err && err.type === "entity.parse.failed") {
      return res.status(422).json({ error: "invalid", message: "invalid json" });
    }
    return res.status(500).json({ error: "internal", message: "Internal error" });
  });

  return app;
}

module.exports = { createApp, TicketHub };
