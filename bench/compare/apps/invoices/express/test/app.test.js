// The eleven tests of bench/compare/apps/invoices/SPEC.md, each on a fresh database with its own seed.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const request = require("supertest");
const { createApp } = require("../src/app");
const { open } = require("../src/db");

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");

const TWO_USERS = `
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO customers (id, owner_id, name, email) VALUES (1, 7, 'Northwind <Ltd>', 'n@example.com'), (2, 8, 'Contoso', 'c@example.com');
INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES
  (1, 7, 1, 'sent', 153450, 1790000001000), (2, 8, 2, 'draft', 500, 1790000002000), (3, 7, 1, 'draft', 0, 1790000003000);
INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES
  (5, 1, 'Design', 2, 15000), (6, 1, 'Build', 1, 123450), (7, 2, 'Hosting', 1, 500);
`;

function setup(seed = TWO_USERS) {
  const db = open(":memory:");
  db.exec(SCHEMA);
  db.exec(seed);
  const app = createApp(db);
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql) => db.prepare(sql).pluck().get(),
    get(url, actor, accept = "application/json") {
      const req = request(app).get(url).set("Accept", accept);
      return actor === null ? req : req.set("x-kumi-actor", `${actor}:user`);
    },
    addLine: (invoice, actor, body) => request(app).post(`/invoices/${invoice}/lines`).set("x-kumi-actor", `${actor}:user`).send(body),
  };
}

test("ping answers without a caller", async () => {
  const res = await setup("").get("/ping", null);
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"ok":true}');
});

test("the invoice as JSON has the invoice, the customer and the lines with computed amounts", async () => {
  const res = await setup().get("/invoices/1", 7);
  assert.equal(res.status, 200);
  assert.equal(
    res.text,
    '{"invoice":{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>","customer_email":"n@example.com"},"lines":[{"id":5,"description":"Design","quantity":2,"unit_price":15000,"amount":30000},{"id":6,"description":"Build","quantity":1,"unit_price":123450,"amount":123450}]}',
  );
});

test("another user's invoice is not found", async () => {
  const res = await setup().get("/invoices/2", 7);
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("a signed-out caller gets 401", async () => {
  const t = setup();
  assert.equal((await t.get("/invoices/1", null)).status, 401);
  assert.equal((await t.get("/invoices/1", null, "text/html")).status, 401);
  assert.equal((await t.get("/invoices", null)).status, 401);
});

test("the invoice page escapes the customer name and shows the total as money", async () => {
  const res = await setup().get("/invoices/1", 7, "text/html");
  assert.equal(res.status, 200);
  assert.ok(res.text.includes("Northwind &lt;Ltd&gt;"), res.text);
  assert.ok(res.text.includes('<th class="num">1,534.50</th>'), res.text);
  assert.ok(res.text.includes('<td>Build</td><td class="num">1</td><td class="num">1,234.50</td><td class="num">1,234.50</td>'), res.text);
});

test("the list returns only the caller's invoices, newest first", async () => {
  const res = await setup().get("/invoices", 7);
  assert.equal(res.status, 200);
  assert.equal(
    res.text,
    '{"invoices":[{"id":3,"status":"draft","total":0,"created_ms":1790000003000,"customer_name":"Northwind <Ltd>"},{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>"}]}',
  );
});

test("the list respects limit and rejects limits out of range", async () => {
  const t = setup();
  const res = await t.get("/invoices?limit=1", 7);
  assert.equal(res.status, 200);
  assert.deepEqual(res.body.invoices.map((invoice) => invoice.id), [3]);
  assert.equal((await t.get("/invoices?limit=0", 7)).status, 422);
  assert.equal((await t.get("/invoices?limit=1000", 7)).status, 422);
});

test("adding a line returns the new line id and updates the stored total", async () => {
  const t = setup();
  const res = await t.addLine(1, 7, { description: "  Test  ", quantity: 3, unit_price: 12050 });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"line_id":8,"total":189600}');
  assert.equal(t.value("SELECT total FROM invoices WHERE id = 1"), 189600);
  assert.equal(t.value("SELECT COUNT(*) FROM lines WHERE id = 8 AND description = 'Test'"), 1);
});

test("adding a line to another user's invoice is not found and changes nothing", async () => {
  const t = setup();
  const res = await t.addLine(2, 7, { description: "Test", quantity: 1, unit_price: 100 });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
  assert.equal(t.value("SELECT COUNT(*) FROM lines"), 3);
  assert.equal(t.value("SELECT total FROM invoices WHERE id = 2"), 500);
});

test("a blank description, a zero quantity and a negative price are each rejected", async () => {
  const t = setup();
  for (const body of [
    { description: "   ", quantity: 1, unit_price: 100 },
    { description: "Test", quantity: 0, unit_price: 100 },
    { description: "Test", quantity: 1, unit_price: -1 },
  ]) {
    const res = await t.addLine(1, 7, body);
    assert.equal(res.status, 422, JSON.stringify(body));
    assert.equal(res.body.error, "invalid");
  }
  assert.equal(t.value("SELECT COUNT(*) FROM lines"), 3);
});

test("a failure after the insert leaves no line and the old total", async (t0) => {
  t0.mock.method(console, "error", () => {}); // the app logs the failure it answers with 500
  const t = setup(`${TWO_USERS} CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END;`);
  const res = await t.addLine(1, 7, { description: "Test", quantity: 1, unit_price: 100 });
  assert.equal(res.status, 500);
  assert.equal(t.value("SELECT COUNT(*) FROM lines"), 3);
  assert.equal(t.value("SELECT total FROM invoices WHERE id = 1"), 153450);
});
