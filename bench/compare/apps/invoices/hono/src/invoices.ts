import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { accepts } from "hono/accepts";
import { validator } from "hono/validator";
import { type Env, requireActor } from "./auth";
import { invoicePage } from "./views";

const MAX_DESCRIPTION = 200;
const MAX_QUANTITY = 1000;
const MAX_UNIT_PRICE = 10000000; // bench-edit

export type Invoice = {
  id: number;
  status: string;
  total: number;
  created_ms: number;
  customer_name: string;
  customer_email: string;
};
export type Line = { id: number; description: string; quantity: number; unit_price: number; amount: number };
type ListedInvoice = Omit<Invoice, "customer_email">;
type NewLine = { description: string; quantity: number; unit_price: number };

const inRange = (value: unknown, min: number, max: number): value is number =>
  Number.isInteger(value) && (value as number) >= min && (value as number) <= max;

export function invoices(db: Database) {
  const app = new Hono<Env>();
  app.use(requireActor);

  const findInvoice = db.query<Invoice, [number, number]>(
    `SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms,
            customers.name AS customer_name, customers.email AS customer_email
     FROM invoices JOIN customers ON customers.id = invoices.customer_id
     WHERE invoices.id = ?1 AND invoices.owner_id = ?2`,
  );
  const findLines = db.query<Line, [number]>(
    `SELECT id, description, quantity, unit_price, quantity * unit_price AS amount
     FROM lines WHERE invoice_id = ?1 ORDER BY id`,
  );
  const listInvoices = db.query<ListedInvoice, [number, number]>(
    `SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name AS customer_name
     FROM invoices JOIN customers ON customers.id = invoices.customer_id
     WHERE invoices.owner_id = ?1 ORDER BY invoices.id DESC LIMIT ?2`,
  );
  const ownInvoice = db.query<{ id: number }, [number, number]>("SELECT id FROM invoices WHERE id = ?1 AND owner_id = ?2");
  const insertLine = db.query<{ id: number }, [number, string, number, number]>(
    "INSERT INTO lines (invoice_id, description, quantity, unit_price) VALUES (?1, ?2, ?3, ?4) RETURNING id",
  );
  const updateTotal = db.query<{ total: number }, [number]>(
    `UPDATE invoices SET total = (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines
     WHERE lines.invoice_id = invoices.id) WHERE id = ?1 RETURNING total`,
  );
  const addLine = db.transaction((id: number, owner: number, line: NewLine) => {
    if (!ownInvoice.get(id, owner)) return null;
    const { id: line_id } = insertLine.get(id, line.description, line.quantity, line.unit_price)!;
    const { total } = updateTotal.get(id)!;
    return { id, line_id, total };
  });

  app.get(
    "/",
    validator("query", (query, c) => {
      const limit = query.limit === undefined ? 20 : typeof query.limit === "string" && /^\d+$/.test(query.limit) ? Number(query.limit) : 0;
      if (!inRange(limit, 1, 100)) return c.json({ error: "invalid", message: "limit: must be from 1 to 100" }, 422);
      return { limit };
    }),
    (c) => c.json({ invoices: listInvoices.all(c.var.actor, c.req.valid("query").limit) }),
  );

  app.get("/:id{[0-9]+}", (c) => {
    const id = Number(c.req.param("id"));
    const invoice = findInvoice.get(id, c.var.actor);
    if (!invoice) return c.notFound();
    const lines = findLines.all(id);
    if (accepts(c, { header: "Accept", supports: ["application/json", "text/html"], default: "application/json" }) === "text/html") {
      return c.html(invoicePage(invoice, lines));
    }
    return c.json({ invoice, lines });
  });

  app.post(
    "/:id{[0-9]+}/lines",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { description, quantity, unit_price } = body as Record<string, unknown>;
      const trimmed = typeof description === "string" ? description.trim() : "";
      if (trimmed === "" || [...trimmed].length > MAX_DESCRIPTION) return invalid(`description: must be 1 to ${MAX_DESCRIPTION} characters`);
      if (!inRange(quantity, 1, MAX_QUANTITY)) return invalid(`quantity: must be from 1 to ${MAX_QUANTITY}`);
      if (!inRange(unit_price, 0, MAX_UNIT_PRICE)) return invalid(`unit_price: must be from 0 to ${MAX_UNIT_PRICE}`);
      return { description: trimmed, quantity, unit_price };
    }),
    (c) => {
      const added = addLine.immediate(Number(c.req.param("id")), c.var.actor, c.req.valid("json"));
      return added ? c.json(added) : c.notFound();
    },
  );

  return app;
}
