// What every test file shares: the app on a new in-memory database with the test's own rows.
import type { Database } from "bun:sqlite";
import { createApp } from "../src/app";
import { open } from "../src/db";

const SCHEMA = await Bun.file(new URL("../schema.sql", import.meta.url)).text();

export function setup(seed = "") {
  const db: Database = open(":memory:");
  db.run(SCHEMA);
  if (seed) db.run(seed);
  const app = createApp(db);
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql: string) => Object.values(db.query(sql).get() as Record<string, number>)[0],
    get: (path: string) => app.request(path, { headers: { Accept: "application/json" } }),
    post: (path: string, actor: number | null, body: unknown) =>
      app.request(path, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...(actor === null ? {} : { "x-kumi-actor": `${actor}:user` }) },
        body: JSON.stringify(body),
      }),
  };
}
