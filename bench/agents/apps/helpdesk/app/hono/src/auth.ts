import type { Database } from "bun:sqlite";
import { createMiddleware } from "hono/factory";
import { forbidden } from "./errors";

export type Actor = { id: number; role: string; org_id: number };
export type Env = { Variables: { actor: Actor } };

/** Reads the signed-in user from `x-kumi-actor: <user id>:<role>` as `c.var.actor`. */
export function requireActor(db: Database) {
  const findOrg = db.query<{ org_id: number }, [number]>("SELECT org_id FROM users WHERE id = ?1");
  return createMiddleware<Env>(async (c, next) => {
    const match = /^(\d+):(\w+)$/.exec(c.req.header("x-kumi-actor") ?? "");
    const user = match && findOrg.get(Number(match[1]));
    if (!user) return c.json({ error: "unauthorized", message: "Sign in to continue." }, 401);
    c.set("actor", { id: Number(match[1]), role: match[2]!, org_id: user.org_id });
    await next();
  });
}

/** Lets only these roles through: `app.post("/", requireRole("agent", "admin"), ...)`. */
export const requireRole = (...roles: string[]) =>
  createMiddleware<Env>(async (c, next) => {
    if (!roles.includes(c.var.actor.role)) return forbidden(c);
    await next();
  });
