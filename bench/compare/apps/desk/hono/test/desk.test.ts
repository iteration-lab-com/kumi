import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { openDb, runJobBatch } from "../src/db";
import { createApp, TicketHub } from "../src/desk";

function setup() {
  const db = openDb(":memory:");
  db.exec(readFileSync(new URL("../../schema.sql", import.meta.url), "utf8"));
  db.exec(`
    INSERT INTO users (id, name, email, role) VALUES
      (1, 'Ada Customer', 'customer1@example.com', 'customer'),
      (2, 'Ben Customer', 'customer2@example.com', 'customer'),
      (451, 'Cara Agent', 'agent1@example.com', 'agent');
    INSERT INTO tickets (id, customer_id, subject, subject_lower, body, status, reply_count, created_ms, updated_ms) VALUES
      (1, 1, 'Billing <question>', 'billing <question>', 'Need help.', 'open', 1, 1790000001000, 1790000002000),
      (2, 2, 'Login trouble', 'login trouble', 'Cannot sign in.', 'open', 1, 1790000003000, 1790000004000),
      (3, 1, 'Closed issue', 'closed issue', 'Resolved.', 'closed', 1, 1790000005000, 1790000006000);
    INSERT INTO replies (id, ticket_id, author_id, body, created_ms) VALUES
      (1, 1, 1, 'Initial.', 1790000002000),
      (2, 2, 2, 'Help.', 1790000004000),
      (3, 3, 451, 'Done.', 1790000006000);
  `);
  const hub = new TicketHub();
  const app = createApp(db, hub);
  return { db, hub, app };
}

describe("desk", () => {
  test("ping returns ok", async () => {
    const { app } = setup();
    const res = await app.request("/ping");
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ ok: true });
  });

  test("customer sees only own tickets, agent sees all", async () => {
    const { app } = setup();
    const c = await app.request("/tickets", { headers: { "x-kumi-actor": "1:customer" } });
    expect(c.status).toBe(200);
    expect((await c.json()).tickets.length).toBe(2);

    const a = await app.request("/tickets?status=open", { headers: { "x-kumi-actor": "451:agent" } });
    expect(a.status).toBe(200);
    expect((await a.json()).tickets.length).toBe(2);
  });

  test("tenant isolation and role enforcement", async () => {
    const { app } = setup();
    expect((await app.request("/tickets/1")).status).toBe(401);
    expect((await app.request("/tickets/1", { headers: { "x-kumi-actor": "1:guest" } })).status).toBe(403);
    expect((await app.request("/tickets/1", { headers: { "x-kumi-actor": "2:customer" } })).status).toBe(404);
    expect((await app.request("/search?q=billing", { headers: { "x-kumi-actor": "1:customer" } })).status).toBe(403);
  });

  test("HTML escapes ticket subject", async () => {
    const { app } = setup();
    const res = await app.request("/tickets/1", {
      headers: { "x-kumi-actor": "451:agent", Accept: "text/html" },
    });
    expect(res.status).toBe(200);
    const html = await res.text();
    expect(html).toContain("&lt;question&gt;");
    expect(html).not.toContain("<question>");
  });

  test("search finds prefix matches", async () => {
    const { app } = setup();
    const res = await app.request("/search?q=Billing", { headers: { "x-kumi-actor": "451:agent" } });
    expect(res.status).toBe(200);
    expect((await res.json()).tickets.length).toBe(1);
  });

  test("add reply updates reply_count, publishes live event, and queues notification", async () => {
    const { db, hub, app } = setup();
    const seen: string[] = [];
    hub.subscribe(1, (msg) => seen.push(msg));

    const res = await app.request("/tickets/1/replies", {
      method: "POST",
      headers: { "x-kumi-actor": "451:agent", "Content-Type": "application/json" },
      body: JSON.stringify({ body: "  On it!  " }),
    });
    expect(res.status).toBe(200);
    const data = await res.json();
    expect(data.reply_count).toBe(2);
    expect(seen).toEqual(["On it!"]);

    expect(runJobBatch(db)).toBe(1);
    const notif = db.query<{ recipient_email: string }, [number]>("SELECT recipient_email FROM notifications WHERE reply_id = ?").get(data.reply_id);
    expect(notif?.recipient_email).toBe("customer1@example.com");
  });

  test("closed ticket rejects replies with 409", async () => {
    const { app } = setup();
    const res = await app.request("/tickets/3/replies", {
      method: "POST",
      headers: { "x-kumi-actor": "451:agent", "Content-Type": "application/json" },
      body: JSON.stringify({ body: "Late reply" }),
    });
    expect(res.status).toBe(409);
    expect((await res.json()).error).toBe("ticket_closed");
  });
});
