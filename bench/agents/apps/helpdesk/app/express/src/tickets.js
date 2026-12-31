const express = require("express");
const { requireRole } = require("./auth");
const { invalid, forbidden, notFound, conflict } = require("./errors");

const STATUSES = ["open", "pending", "closed"];
const PRIORITIES = ["low", "normal", "high", "urgent"];

/** The trimmed text when it has 1 to `max` characters, else null. */
function text(value, max) {
  const trimmed = typeof value === "string" ? value.trim() : "";
  return trimmed !== "" && [...trimmed].length <= max ? trimmed : null;
}

/** The routes under /tickets, on the given database. */
function tickets(db) {
  const router = express.Router();
  router.use(requireRole("customer", "agent", "admin"));

  const LISTED = `SELECT tickets.id, tickets.subject, tickets.status, tickets.priority,
      customers.name AS customer_name, assignees.name AS assignee_name, tickets.created_at
    FROM tickets
    JOIN users AS customers ON customers.id = tickets.customer_id
    LEFT JOIN users AS assignees ON assignees.id = tickets.assignee_id`;
  const listOfOrg = db.prepare(`${LISTED} WHERE tickets.org_id = @org_id AND (@status IS NULL OR tickets.status = @status) ORDER BY tickets.id DESC LIMIT @limit`);
  const listOfCustomer = db.prepare(`${LISTED} WHERE tickets.customer_id = @id AND (@status IS NULL OR tickets.status = @status) ORDER BY tickets.id DESC LIMIT @limit`);

  const FULL = `SELECT tickets.id, tickets.subject, tickets.body, tickets.status, tickets.priority,
      tickets.customer_id, customers.name AS customer_name, tickets.assignee_id, assignees.name AS assignee_name,
      tickets.created_at, tickets.updated_at
    FROM tickets
    JOIN users AS customers ON customers.id = tickets.customer_id
    LEFT JOIN users AS assignees ON assignees.id = tickets.assignee_id`;
  const findInOrg = db.prepare(`${FULL} WHERE tickets.id = ? AND tickets.org_id = ?`);
  const findOwn = db.prepare(`${FULL} WHERE tickets.id = ? AND tickets.customer_id = ?`);

  const findReplies = db.prepare(
    `SELECT replies.id, replies.author_id, users.name AS author_name, replies.body, replies.internal, replies.created_at
     FROM replies JOIN users ON users.id = replies.author_id
     WHERE replies.ticket_id = ? ORDER BY replies.created_at, replies.id`,
  );
  const insertTicket = db.prepare(
    `INSERT INTO tickets (org_id, customer_id, subject, body, status, priority, created_at, updated_at)
     VALUES (@org_id, @customer_id, @subject, @body, 'open', @priority, @now, @now)`,
  );
  const insertReply = db.prepare("INSERT INTO replies (ticket_id, author_id, body, internal, created_at) VALUES (?, ?, ?, ?, ?)");
  const touch = db.prepare("UPDATE tickets SET updated_at = ? WHERE id = ?");

  /** The ticket named in the URL when the caller may see it, else undefined. */
  function visibleTicket(req) {
    if (!/^\d+$/.test(req.params.id)) return undefined;
    const { id, role, org_id } = req.actor;
    return role === "customer" ? findOwn.get(req.params.id, id) : findInOrg.get(req.params.id, org_id);
  }

  router.get("/", (req, res) => {
    const { status = null, limit = "20" } = req.query;
    if (status !== null && !STATUSES.includes(status)) throw invalid(`status: must be one of ${STATUSES.join(", ")}`);
    if (typeof limit !== "string" || !/^\d{1,3}$/.test(limit) || Number(limit) < 1 || Number(limit) > 100) throw invalid("limit: must be from 1 to 100");
    const { id, role, org_id } = req.actor;
    const list = role === "customer" ? listOfCustomer : listOfOrg;
    res.json({ tickets: list.all({ id, org_id, status, limit: Number(limit) }) });
  });

  router.get("/:id", (req, res) => {
    const ticket = visibleTicket(req);
    if (!ticket) throw notFound();
    const replies = findReplies
      .all(ticket.id)
      .map((reply) => ({ ...reply, internal: reply.internal === 1 }))
      .filter((reply) => req.actor.role !== "customer" || !reply.internal);
    res.format({
      json: () => res.json({ ticket, replies }),
      html: () => res.render("ticket", { ticket, replies }),
    });
  });

  router.post("/", (req, res) => {
    if (req.actor.role !== "customer") throw forbidden();
    const { priority = "normal", ...rest } = req.body ?? {};
    const subject = text(rest.subject, 200);
    const body = text(rest.body, 5000);
    if (!subject) throw invalid("subject: must be 1 to 200 characters");
    if (!body) throw invalid("body: must be 1 to 5000 characters");
    if (!PRIORITIES.includes(priority)) throw invalid(`priority: must be one of ${PRIORITIES.join(", ")}`);
    const { id: customer_id, org_id } = req.actor;
    const { lastInsertRowid: id } = insertTicket.run({ org_id, customer_id, subject, body, priority, now: Date.now() });
    res.status(201).json({ id, status: "open", priority });
  });

  router.post("/:id/replies", (req, res) => {
    const { internal = false } = req.body ?? {};
    const body = text(req.body?.body, 5000);
    if (!body) throw invalid("body: must be 1 to 5000 characters");
    if (typeof internal !== "boolean") throw invalid("internal: must be true or false");
    if (internal && req.actor.role === "customer") throw forbidden();
    const created = db.transaction(() => {
      const ticket = visibleTicket(req);
      if (!ticket) throw notFound();
      if (ticket.status === "closed") throw conflict("ticket_closed", "This ticket is closed.");
      const now = Date.now();
      const { lastInsertRowid: id } = insertReply.run(ticket.id, req.actor.id, body, internal ? 1 : 0, now);
      touch.run(now, ticket.id);
      return { id, ticket_id: ticket.id, internal };
    }).immediate();
    // Only now is it committed.
    res.status(201).json(created);
  });

  return router;
}

module.exports = tickets;
