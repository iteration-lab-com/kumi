import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { validator } from "hono/validator";
import { type Env, requireActor } from "../auth";
import { type Adjustment, type Row, inRange, isText } from "../validate";

const MAX_NOTE = 200;

/** The routes under /g00, on the given database. */
export function g00(db: Database) {
  const app = new Hono<Env>();
  app.use(requireActor);

  // POST /g00/s000/:id: adjust a row in invoices and post the change to the ledger.
  const S000_MIN_AMOUNT = -1000;
  const S000_MAX_AMOUNT = 100000; // bench-edit
  const s000Row = db.query<Row, [number, number]>("SELECT id, amount FROM invoices WHERE id = ?1 AND owner_id = ?2");
  const s000SetAmount = db.query<null, [number, number]>("UPDATE invoices SET amount = ?1 WHERE id = ?2");
  const s000Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('invoices', ?1, ?2, ?3)");
  const s000Entries = db.query<{ entries: number }, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = 'invoices' AND ref_id = ?1");
  const s000 = db.transaction((id: number, owner: number, input: Adjustment) => {
    const row = s000Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s000SetAmount.run(total, row.id);
    s000Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s000Entries.get(row.id)!.entries };
  });
  app.post(
    "/s000/:id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { amount, note } = body as Record<string, unknown>;
      if (!inRange(amount, S000_MIN_AMOUNT, S000_MAX_AMOUNT)) return invalid(`amount: must be from ${S000_MIN_AMOUNT} to ${S000_MAX_AMOUNT}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
      return { amount, note };
    }),
    (c) => {
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({ error: "zero_amount", message: "The change must not be zero." }, 422);
      const adjusted = s000.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    },
  );

  // POST /g00/s001/:id: adjust a row in contracts and post the change to the ledger.
  const S001_MIN_AMOUNT = -1001;
  const S001_MAX_AMOUNT = 100001;
  const s001Row = db.query<Row, [number, number]>("SELECT id, amount FROM contracts WHERE id = ?1 AND owner_id = ?2");
  const s001SetAmount = db.query<null, [number, number]>("UPDATE contracts SET amount = ?1 WHERE id = ?2");
  const s001Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('contracts', ?1, ?2, ?3)");
  const s001Entries = db.query<{ entries: number }, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = 'contracts' AND ref_id = ?1");
  const s001 = db.transaction((id: number, owner: number, input: Adjustment) => {
    const row = s001Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s001SetAmount.run(total, row.id);
    s001Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s001Entries.get(row.id)!.entries };
  });
  app.post(
    "/s001/:id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { amount, note } = body as Record<string, unknown>;
      if (!inRange(amount, S001_MIN_AMOUNT, S001_MAX_AMOUNT)) return invalid(`amount: must be from ${S001_MIN_AMOUNT} to ${S001_MAX_AMOUNT}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
      return { amount, note };
    }),
    (c) => {
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({ error: "zero_amount", message: "The change must not be zero." }, 422);
      const adjusted = s001.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    },
  );

  // POST /g00/s002/:id: adjust a row in customers and post the change to the ledger.
  const S002_MIN_AMOUNT = -1002;
  const S002_MAX_AMOUNT = 100002;
  const s002Row = db.query<Row, [number, number]>("SELECT id, amount FROM customers WHERE id = ?1 AND owner_id = ?2");
  const s002SetAmount = db.query<null, [number, number]>("UPDATE customers SET amount = ?1 WHERE id = ?2");
  const s002Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('customers', ?1, ?2, ?3)");
  const s002Entries = db.query<{ entries: number }, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = 'customers' AND ref_id = ?1");
  const s002 = db.transaction((id: number, owner: number, input: Adjustment) => {
    const row = s002Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s002SetAmount.run(total, row.id);
    s002Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s002Entries.get(row.id)!.entries };
  });
  app.post(
    "/s002/:id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { amount, note } = body as Record<string, unknown>;
      if (!inRange(amount, S002_MIN_AMOUNT, S002_MAX_AMOUNT)) return invalid(`amount: must be from ${S002_MIN_AMOUNT} to ${S002_MAX_AMOUNT}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
      return { amount, note };
    }),
    (c) => {
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({ error: "zero_amount", message: "The change must not be zero." }, 422);
      const adjusted = s002.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    },
  );

  return app;
}
