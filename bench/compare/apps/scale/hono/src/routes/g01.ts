import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { validator } from "hono/validator";
import { type Env, requireActor } from "../auth";
import { type Adjustment, type Row, inRange, isText } from "../validate";

const MAX_NOTE = 200;

/** The routes under /g01, on the given database. */
export function g01(db: Database) {
  const app = new Hono<Env>();
  app.use(requireActor);

  // POST /g01/s003/:id: adjust a row in products and post the change to the ledger.
  const S003_MIN_AMOUNT = -1003;
  const S003_MAX_AMOUNT = 100003;
  const s003Row = db.query<Row, [number, number]>("SELECT id, amount FROM products WHERE id = ?1 AND owner_id = ?2");
  const s003SetAmount = db.query<null, [number, number]>("UPDATE products SET amount = ?1 WHERE id = ?2");
  const s003Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('products', ?1, ?2, ?3)");
  const s003Entries = db.query<{ entries: number }, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = 'products' AND ref_id = ?1");
  const s003 = db.transaction((id: number, owner: number, input: Adjustment) => {
    const row = s003Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s003SetAmount.run(total, row.id);
    s003Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s003Entries.get(row.id)!.entries };
  });
  app.post(
    "/s003/:id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { amount, note } = body as Record<string, unknown>;
      if (!inRange(amount, S003_MIN_AMOUNT, S003_MAX_AMOUNT)) return invalid(`amount: must be from ${S003_MIN_AMOUNT} to ${S003_MAX_AMOUNT}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
      return { amount, note };
    }),
    (c) => {
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({ error: "zero_amount", message: "The change must not be zero." }, 422);
      const adjusted = s003.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    },
  );

  // POST /g01/s004/:id: adjust a row in orders and post the change to the ledger.
  const S004_MIN_AMOUNT = -1004;
  const S004_MAX_AMOUNT = 100004;
  const s004Row = db.query<Row, [number, number]>("SELECT id, amount FROM orders WHERE id = ?1 AND owner_id = ?2");
  const s004SetAmount = db.query<null, [number, number]>("UPDATE orders SET amount = ?1 WHERE id = ?2");
  const s004Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('orders', ?1, ?2, ?3)");
  const s004Entries = db.query<{ entries: number }, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = 'orders' AND ref_id = ?1");
  const s004 = db.transaction((id: number, owner: number, input: Adjustment) => {
    const row = s004Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s004SetAmount.run(total, row.id);
    s004Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s004Entries.get(row.id)!.entries };
  });
  app.post(
    "/s004/:id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { amount, note } = body as Record<string, unknown>;
      if (!inRange(amount, S004_MIN_AMOUNT, S004_MAX_AMOUNT)) return invalid(`amount: must be from ${S004_MIN_AMOUNT} to ${S004_MAX_AMOUNT}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
      return { amount, note };
    }),
    (c) => {
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({ error: "zero_amount", message: "The change must not be zero." }, 422);
      const adjusted = s004.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    },
  );

  // POST /g01/s005/:id: adjust a row in payments and post the change to the ledger.
  const S005_MIN_AMOUNT = -1005;
  const S005_MAX_AMOUNT = 100005;
  const s005Row = db.query<Row, [number, number]>("SELECT id, amount FROM payments WHERE id = ?1 AND owner_id = ?2");
  const s005SetAmount = db.query<null, [number, number]>("UPDATE payments SET amount = ?1 WHERE id = ?2");
  const s005Post = db.query<null, [number, number, string]>("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('payments', ?1, ?2, ?3)");
  const s005Entries = db.query<{ entries: number }, [number]>("SELECT COUNT(*) AS entries FROM ledger WHERE source = 'payments' AND ref_id = ?1");
  const s005 = db.transaction((id: number, owner: number, input: Adjustment) => {
    const row = s005Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s005SetAmount.run(total, row.id);
    s005Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s005Entries.get(row.id)!.entries };
  });
  app.post(
    "/s005/:id{[0-9]+}",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body !== "object" || body === null) return invalid("the body must be a JSON object");
      const { amount, note } = body as Record<string, unknown>;
      if (!inRange(amount, S005_MIN_AMOUNT, S005_MAX_AMOUNT)) return invalid(`amount: must be from ${S005_MIN_AMOUNT} to ${S005_MAX_AMOUNT}`);
      if (!isText(note, MAX_NOTE)) return invalid(`note: must be text of at most ${MAX_NOTE} characters`);
      return { amount, note };
    }),
    (c) => {
      const input = c.req.valid("json");
      if (input.amount === 0) return c.json({ error: "zero_amount", message: "The change must not be zero." }, 422);
      const adjusted = s005.immediate(Number(c.req.param("id")), c.var.actor, input);
      return adjusted ? c.json(adjusted) : c.notFound();
    },
  );

  return app;
}
