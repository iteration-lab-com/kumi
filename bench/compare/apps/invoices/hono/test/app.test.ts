// The eleven tests of bench/compare/apps/invoices/SPEC.md, each on a fresh database with its own seed.
import { Database } from "bun:sqlite";
import { expect, test } from "bun:test";
import { createApp } from "../src/app";
import { open } from "../src/db";

const SCHEMA = await Bun.file(new URL("../../schema.sql", import.meta.url)).text();

const TWO_USERS = `
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO customers (id, owner_id, name, email) VALUES (1, 7, 'Northwind <Ltd>', 'n@example.com'), (2, 8, 'Contoso', 'c@example.com');
INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES
  (1, 7, 1, 'sent', 153450, 1790000001000), (2, 8, 2, 'draft', 500, 1790000002000), (3, 7, 1, 'draft', 0, 1790000003000);
INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES
  (5, 1, 'Design', 2, 15000), (6, 1, 'Build', 1, 123450), (7, 2, 'Hosting', 1, 500);
`;

const JSON_TYPE = "application/json";

function setup(seed = TWO_USERS) {
  const db: Database = open(":memory:");
  db.run(SCHEMA);
  if (seed) db.run(seed);
  const app = createApp(db);
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql: string) => Object.values(db.query(sql).get() as Record<string, number>)[0],
    get: (path: string, actor: number | null, accept = JSON_TYPE) =>
      app.request(path, { headers: { Accept: accept, ...(actor === null ? {} : { "x-kumi-actor": `${actor}:user` }) } }),
    addLine: (invoice: number, actor: number, body: unknown) =>
      app.request(`/invoices/${invoice}/lines`, {
        method: "POST",
        headers: { "Content-Type": JSON_TYPE, "x-kumi-actor": `${actor}:user` },
        body: JSON.stringify(body),
      }),
  };
}

test("ping answers without a caller", async () => {
  const res = await setup("").get("/ping", null);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("the invoice as JSON has the invoice, the customer and the lines with computed amounts", async () => {
  const res = await setup().get("/invoices/1", 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe(
    '{"invoice":{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>","customer_email":"n@example.com"},"lines":[{"id":5,"description":"Design","quantity":2,"unit_price":15000,"amount":30000},{"id":6,"description":"Build","quantity":1,"unit_price":123450,"amount":123450}]}',
  );
});

test("another user's invoice is not found", async () => {
  const res = await setup().get("/invoices/2", 7);
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("a signed-out caller gets 401", async () => {
  const t = setup();
  expect((await t.get("/invoices/1", null)).status).toBe(401);
  expect((await t.get("/invoices/1", null, "text/html")).status).toBe(401);
  expect((await t.get("/invoices", null)).status).toBe(401);
});

test("the invoice page escapes the customer name and shows the total as money", async () => {
  const res = await setup().get("/invoices/1", 7, "text/html");
  expect(res.status).toBe(200);
  const page = await res.text();
  expect(page).toContain("Northwind &lt;Ltd&gt;");
  expect(page).toContain('<th class="num">1,534.50</th>');
  expect(page).toContain('<td>Build</td><td class="num">1</td><td class="num">1,234.50</td><td class="num">1,234.50</td>');
});

test("the list returns only the caller's invoices, newest first", async () => {
  const res = await setup().get("/invoices", 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe(
    '{"invoices":[{"id":3,"status":"draft","total":0,"created_ms":1790000003000,"customer_name":"Northwind <Ltd>"},{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>"}]}',
  );
});

test("the list respects limit and rejects limits out of range", async () => {
  const t = setup();
  const res = await t.get("/invoices?limit=1", 7);
  expect(res.status).toBe(200);
  expect(((await res.json()) as { invoices: { id: number }[] }).invoices.map((i) => i.id)).toEqual([3]);
  expect((await t.get("/invoices?limit=0", 7)).status).toBe(422);
  expect((await t.get("/invoices?limit=1000", 7)).status).toBe(422);
});

test("adding a line returns the new line id and updates the stored total", async () => {
  const t = setup();
  const res = await t.addLine(1, 7, { description: "  Test  ", quantity: 3, unit_price: 12050 });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"line_id":8,"total":189600}');
  expect(t.value("SELECT total FROM invoices WHERE id = 1")).toBe(189600);
  expect(t.value("SELECT COUNT(*) FROM lines WHERE id = 8 AND description = 'Test'")).toBe(1);
});

test("adding a line to another user's invoice is not found and changes nothing", async () => {
  const t = setup();
  const res = await t.addLine(2, 7, { description: "Test", quantity: 1, unit_price: 100 });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
  expect(t.value("SELECT COUNT(*) FROM lines")).toBe(3);
  expect(t.value("SELECT total FROM invoices WHERE id = 2")).toBe(500);
});

test("a blank description, a zero quantity and a negative price are each rejected", async () => {
  const t = setup();
  for (const body of [
    { description: "   ", quantity: 1, unit_price: 100 },
    { description: "Test", quantity: 0, unit_price: 100 },
    { description: "Test", quantity: 1, unit_price: -1 },
  ]) {
    const res = await t.addLine(1, 7, body);
    expect(res.status).toBe(422);
    expect(await res.json()).toMatchObject({ error: "invalid" });
  }
  expect(t.value("SELECT COUNT(*) FROM lines")).toBe(3);
});

test("a failure after the insert leaves no line and the old total", async () => {
  const t = setup(
    `${TWO_USERS} CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END;`,
  );
  const res = await t.addLine(1, 7, { description: "Test", quantity: 1, unit_price: 100 });
  expect(res.status).toBe(500);
  expect(t.value("SELECT COUNT(*) FROM lines")).toBe(3);
  expect(t.value("SELECT total FROM invoices WHERE id = 1")).toBe(153450);
});
