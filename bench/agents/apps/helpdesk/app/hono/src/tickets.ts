import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { accepts } from "hono/accepts";
import { validator } from "hono/validator";
import { type Actor, type Env, requireRole } from "./auth";
import { conflict, forbidden, invalid, notFound } from "./errors";
import { ticketPage } from "./views";

const STATUSES = ["open", "pending", "closed"];
const PRIORITIES = ["low", "normal", "high", "urgent"];

export type ListedTicket = {
  id: number;
  subject: string;
  status: string;
  priority: string;
  customer_name: string;
  assignee_name: string | null;
  created_at: number;
};
export type Ticket = ListedTicket & { body: string; customer_id: number; assignee_id: number | null; updated_at: number };
export type Reply = { id: number; author_id: number; author_name: string; body: string; internal: boolean; created_at: number };

/** The trimmed text when it has 1 to `max` characters, else null. */
function text(value: unknown, max: number): string | null {
  const trimmed = typeof value === "string" ? value.trim() : "";
  return trimmed !== "" && [...trimmed].length <= max ? trimmed : null;
}

/** The fields of a JSON body; none when it is not an object. */
const fields = (body: unknown) => (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;

/** The routes under /tickets, on the given database. */
export function tickets(db: Database) {
  const app = new Hono<Env>();
  app.use(requireRole("customer", "agent", "admin"));

  const LISTED = `SELECT tickets.id, tickets.subject, tickets.status, tickets.priority,
      customers.name AS customer_name, assignees.name AS assignee_name, tickets.created_at
    FROM tickets
    JOIN users AS customers ON customers.id = tickets.customer_id
    LEFT JOIN users AS assignees ON assignees.id = tickets.assignee_id`;
  type ListArgs = [number, string | null, number];
  const listOfOrg = db.query<ListedTicket, ListArgs>(`${LISTED} WHERE tickets.org_id = ?1 AND (?2 IS NULL OR tickets.status = ?2) ORDER BY tickets.id DESC LIMIT ?3`);
  const listOfCustomer = db.query<ListedTicket, ListArgs>(`${LISTED} WHERE tickets.customer_id = ?1 AND (?2 IS NULL OR tickets.status = ?2) ORDER BY tickets.id DESC LIMIT ?3`);

  const FULL = `SELECT tickets.id, tickets.subject, tickets.body, tickets.status, tickets.priority,
      tickets.customer_id, customers.name AS customer_name, tickets.assignee_id, assignees.name AS assignee_name,
      tickets.created_at, tickets.updated_at
    FROM tickets
    JOIN users AS customers ON customers.id = tickets.customer_id
    LEFT JOIN users AS assignees ON assignees.id = tickets.assignee_id`;
  const findInOrg = db.query<Ticket, [number, number]>(`${FULL} WHERE tickets.id = ?1 AND tickets.org_id = ?2`);
  const findOwn = db.query<Ticket, [number, number]>(`${FULL} WHERE tickets.id = ?1 AND tickets.customer_id = ?2`);

  const findReplies = db.query<Omit<Reply, "internal"> & { internal: number }, [number]>(
    `SELECT replies.id, replies.author_id, users.name AS author_name, replies.body, replies.internal, replies.created_at
     FROM replies JOIN users ON users.id = replies.author_id
     WHERE replies.ticket_id = ?1 ORDER BY replies.created_at, replies.id`,
  );
  const insertTicket = db.query<{ id: number }, [number, number, string, string, string, number]>(
    `INSERT INTO tickets (org_id, customer_id, subject, body, status, priority, created_at, updated_at)
     VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?6) RETURNING id`,
  );
  const insertReply = db.query<{ id: number }, [number, number, string, number, number]>(
    "INSERT INTO replies (ticket_id, author_id, body, internal, created_at) VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
  );
  const touch = db.query<null, [number, number]>("UPDATE tickets SET updated_at = ?1 WHERE id = ?2");

  /** The ticket when the caller may see it, else null. */
  const visibleTicket = (id: number, actor: Actor) => (actor.role === "customer" ? findOwn.get(id, actor.id) : findInOrg.get(id, actor.org_id));

  app.get(
    "/",
    validator("query", (query, c) => {
      const { status = null, limit = "20" } = query;
      if (status !== null && !(typeof status === "string" && STATUSES.includes(status))) return invalid(c, `status: must be one of ${STATUSES.join(", ")}`);
      if (typeof limit !== "string" || !/^\d{1,3}$/.test(limit) || Number(limit) < 1 || Number(limit) > 100) return invalid(c, "limit: must be from 1 to 100");
      return { status, limit: Number(limit) };
    }),
    (c) => {
      const { status, limit } = c.req.valid("query");
      const { id, role, org_id } = c.var.actor;
      return c.json({ tickets: role === "customer" ? listOfCustomer.all(id, status, limit) : listOfOrg.all(org_id, status, limit) });
    },
  );

  app.get("/:id{[0-9]+}", (c) => {
    const ticket = visibleTicket(Number(c.req.param("id")), c.var.actor);
    if (!ticket) return notFound(c);
    const replies: Reply[] = findReplies
      .all(ticket.id)
      .map((reply) => ({ ...reply, internal: reply.internal === 1 }))
      .filter((reply) => c.var.actor.role !== "customer" || !reply.internal);
    if (accepts(c, { header: "Accept", supports: ["application/json", "text/html"], default: "application/json" }) === "text/html") {
      return c.html(ticketPage(ticket, replies));
    }
    return c.json({ ticket, replies });
  });

  app.post(
    "/",
    requireRole("customer"),
    validator("json", (json, c) => {
      const { priority = "normal", ...rest } = fields(json);
      const subject = text(rest.subject, 200);
      const body = text(rest.body, 5000);
      if (!subject) return invalid(c, "subject: must be 1 to 200 characters");
      if (!body) return invalid(c, "body: must be 1 to 5000 characters");
      if (typeof priority !== "string" || !PRIORITIES.includes(priority)) return invalid(c, `priority: must be one of ${PRIORITIES.join(", ")}`);
      return { subject, body, priority };
    }),
    (c) => {
      const { subject, body, priority } = c.req.valid("json");
      const { id } = insertTicket.get(c.var.actor.org_id, c.var.actor.id, subject, body, priority, Date.now())!;
      return c.json({ id, status: "open", priority }, 201);
    },
  );

  app.post(
    "/:id{[0-9]+}/replies",
    validator("json", (json, c) => {
      const { internal = false, ...rest } = fields(json);
      const body = text(rest.body, 5000);
      if (!body) return invalid(c, "body: must be 1 to 5000 characters");
      if (typeof internal !== "boolean") return invalid(c, "internal: must be true or false");
      return { body, internal };
    }),
    (c) => {
      const { body, internal } = c.req.valid("json");
      const actor = c.var.actor;
      if (internal && actor.role === "customer") return forbidden(c);
      return db
        .transaction(() => {
          const ticket = visibleTicket(Number(c.req.param("id")), actor);
          if (!ticket) return notFound(c);
          if (ticket.status === "closed") return conflict(c, "ticket_closed", "This ticket is closed.");
          const now = Date.now();
          const { id } = insertReply.get(ticket.id, actor.id, body, internal ? 1 : 0, now)!;
          touch.run(now, ticket.id);
          return c.json({ id, ticket_id: ticket.id, internal }, 201);
        })
        .immediate();
    },
  );

  return app;
}
