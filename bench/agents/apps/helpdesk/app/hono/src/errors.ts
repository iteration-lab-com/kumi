import type { Context } from "hono";

/** The answers every route gives when it refuses a request. */
export const invalid = (c: Context, message: string) => c.json({ error: "invalid", message }, 422);
export const forbidden = (c: Context) => c.json({ error: "forbidden", message: "You may not do this." }, 403);
export const notFound = (c: Context) => c.json({ error: "not_found", message: "Not found." }, 404);
export const conflict = (c: Context, error: string, message: string) => c.json({ error, message }, 409);
