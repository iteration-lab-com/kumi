import { nowMs, writeTransaction } from "./db.js";
import WelcomeJob from "./jobs/welcome_job.js";
import { inTransaction } from "./queue.js";

const MAX_EMAIL = 200; // bench-edit
const MAX_NAME = 100;

/** The email trimmed and in lower case and the name trimmed, or the reason they are refused. */
function checked(body) {
  if (typeof body?.email !== "string" || typeof body.name !== "string") return { invalid: "email and name must be text" };
  const email = body.email.trim().toLowerCase();
  const name = body.name.trim();
  const parts = email.split("@");
  if (email.length < 3 || email.length > MAX_EMAIL) return { invalid: `email: must be 3 to ${MAX_EMAIL} characters` };
  if (parts.length !== 2 || !parts[0] || !parts[1]) return { invalid: "email: must contain exactly one @ with text on both sides" };
  if (name.length < 1 || name.length > MAX_NAME) return { invalid: `name: must be 1 to ${MAX_NAME} characters` };
  return { email, name };
}

/** `POST /signups`: store the account and queue its welcome mail, in one transaction. */
export function signup(db) {
  return async (req, res) => {
    const { email, name, invalid } = checked(req.body);
    if (invalid) return res.status(422).json({ error: "invalid", message: invalid });
    const id = await writeTransaction(db, async (trx) => {
      if (await trx("accounts").where({ email }).first("id")) return null;
      const now = nowMs();
      const [accountId] = await trx("accounts").insert({ email, name, created_ms: now, last_seen_ms: now, welcomed: 0, dormant: 0 });
      await WelcomeJob.dispatch({ accountId }).with(inTransaction(trx));
      return accountId;
    });
    if (id === null) return res.status(409).json({ error: "taken", message: "That email address already has an account." });
    res.json({ id });
  };
}
