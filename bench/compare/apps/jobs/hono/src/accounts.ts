import type { Database } from "bun:sqlite";
import { Hono } from "hono";
import { validator } from "hono/validator";
import { nowMs } from "./db";
import { DURABLE, type Queues } from "./jobs";

const MAX_EMAIL = 200; // bench-edit
const MAX_NAME = 100;

/** `POST /signups`: store the account, then queue its welcome mail. */
export function signups(db: Database, queues: Queues) {
  const app = new Hono();
  const byEmail = db.query<{ id: number }, [string]>("SELECT id FROM accounts WHERE email = ?1");
  const insert = db.query<{ id: number }, [string, string, number]>(
    "INSERT INTO accounts (email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES (?1, ?2, ?3, ?3, 0, 0) RETURNING id",
  );
  const create = db.transaction((email: string, name: string) => (byEmail.get(email) ? null : insert.get(email, name, nowMs())!.id));

  app.post(
    "/",
    validator("json", (body, c) => {
      const invalid = (message: string) => c.json({ error: "invalid", message }, 422);
      if (typeof body?.email !== "string" || typeof body.name !== "string") return invalid("email and name must be text");
      const email = body.email.trim().toLowerCase();
      const name = body.name.trim();
      const parts = email.split("@");
      if (email.length < 3 || email.length > MAX_EMAIL) return invalid(`email: must be 3 to ${MAX_EMAIL} characters`);
      if (parts.length !== 2 || !parts[0] || !parts[1]) return invalid("email: must contain exactly one @ with text on both sides");
      if (name.length < 1 || name.length > MAX_NAME) return invalid(`name: must be 1 to ${MAX_NAME} characters`);
      return { email, name };
    }),
    async (c) => {
      const { email, name } = c.req.valid("json");
      const id = create.immediate(email, name);
      if (id === null) return c.json({ error: "taken", message: "That email address already has an account." }, 409);
      // The queue has its own connection to the file, so the job is not part of the transaction above:
      // it is queued once the account is committed, and written to disk before the request is answered.
      await queues.welcome.add("welcome", { accountId: id }, DURABLE);
      return c.json({ id });
    },
  );
  return app;
}
