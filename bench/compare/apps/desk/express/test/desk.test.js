const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const request = require("supertest");
const { openDb, runJobBatch } = require("../src/db");
const { createApp, TicketHub } = require("../src/desk");

function setup() {
  const db = openDb(":memory:");
  db.exec(fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8"));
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
  it("ping returns ok", async () => {
    const { app } = setup();
    const res = await request(app).get("/ping");
    assert.equal(res.status, 200);
    assert.deepEqual(res.body, { ok: true });
  });

  it("customer sees only own tickets, agent sees all", async () => {
    const { app } = setup();
    const c = await request(app).get("/tickets").set("x-kumi-actor", "1:customer");
    assert.equal(c.status, 200);
    assert.equal(c.body.tickets.length, 2);

    const a = await request(app).get("/tickets?status=open").set("x-kumi-actor", "451:agent");
    assert.equal(a.status, 200);
    assert.equal(a.body.tickets.length, 2);
  });

  it("enforces tenant isolation and roles", async () => {
    const { app } = setup();
    assert.equal((await request(app).get("/tickets/1")).status, 401);
    assert.equal((await request(app).get("/tickets/1").set("x-kumi-actor", "1:guest")).status, 403);
    assert.equal((await request(app).get("/tickets/1").set("x-kumi-actor", "2:customer")).status, 404);
    assert.equal((await request(app).get("/search?q=billing").set("x-kumi-actor", "1:customer")).status, 403);
  });

  it("HTML escapes subject", async () => {
    const { app } = setup();
    const res = await request(app).get("/tickets/1").set("x-kumi-actor", "451:agent").set("Accept", "text/html");
    assert.equal(res.status, 200);
    assert.ok(res.text.includes("&lt;question&gt;"));
    assert.ok(!res.text.includes("<question>"));
  });

  it("add reply updates reply_count, publishes live event, and queues notification", async () => {
    const { db, hub, app } = setup();
    const seen = [];
    hub.subscribe(1, (msg) => seen.push(msg));
    const res = await request(app)
      .post("/tickets/1/replies")
      .set("x-kumi-actor", "451:agent")
      .send({ body: "  On it!  " });
    assert.equal(res.status, 200);
    assert.equal(res.body.reply_count, 2);
    assert.deepEqual(seen, ["On it!"]);
    assert.equal(runJobBatch(db), 1);
    const notif = db.prepare("SELECT recipient_email FROM notifications WHERE reply_id = ?").get(res.body.reply_id);
    assert.equal(notif.recipient_email, "customer1@example.com");
  });

  it("closed ticket rejects replies with 409", async () => {
    const { app } = setup();
    const res = await request(app)
      .post("/tickets/3/replies")
      .set("x-kumi-actor", "451:agent")
      .send({ body: "Too late" });
    assert.equal(res.status, 409);
    assert.equal(res.body.error, "ticket_closed");
  });
});
