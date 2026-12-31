import { createMiddleware } from "hono/factory";

export type Env = { Variables: { actor: number } };

/** The signed-in account, read from `x-kumi-actor: <account id>:user`. */
export const requireActor = createMiddleware<Env>(async (c, next) => {
  const id = /^(\d+):/.exec(c.req.header("x-kumi-actor") ?? "")?.[1];
  if (id === undefined) return c.json({ error: "unauthorized", message: "Sign in to continue." }, 401);
  c.set("actor", Number(id));
  await next();
});
