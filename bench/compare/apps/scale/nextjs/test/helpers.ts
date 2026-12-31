// What every test file shares: a new in-memory database with the test's own rows, and a request to a Route Handler.
import fs from "node:fs";
import path from "node:path";
import { NextRequest } from "next/server";
import { open, setDatabase } from "@/lib/db";

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "schema.sql"), "utf8");

type Handler = (request: NextRequest, ctx: { params: Promise<{ id: string }> }) => Promise<Response>;

export function setup(seed = "") {
  const db = open(":memory:");
  db.exec(SCHEMA);
  if (seed) db.exec(seed);
  setDatabase(db);
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql: string) => db.prepare(sql).pluck().get(),
    /** Call the handler of `POST <address>` as Next.js does: the request, and the `id` of the address. */
    post: (handler: Handler, address: string, actor: number | null, body: unknown) =>
      handler(
        new NextRequest(`http://test${address}`, {
          method: "POST",
          headers: { "Content-Type": "application/json", ...(actor === null ? {} : { "x-kumi-actor": `${actor}:user` }) },
          body: JSON.stringify(body),
        }),
        { params: Promise.resolve({ id: address.slice(address.lastIndexOf("/") + 1) }) },
      ),
  };
}
