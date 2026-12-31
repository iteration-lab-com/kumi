// The eleven tests of bench/compare/apps/invoices/SPEC.md, each on a fresh database with its own seed.
// Route Handlers are called with a request, as functions. The page is an async Server Component:
// it is called with the request's headers mocked and what it returns is rendered to HTML.
import fs from "node:fs";
import path from "node:path";
import { NextRequest } from "next/server";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, test, vi } from "vitest";
import { GET as invoiceJson } from "@/app/api/invoices/[id]/route";
import { POST as addLineTo } from "@/app/invoices/[id]/lines/route";
import InvoicePage from "@/app/invoices/[id]/page";
import { GET as list } from "@/app/invoices/route";
import { GET as ping } from "@/app/ping/route";
import { open } from "@/lib/db";
import { setDatabase } from "@/lib/invoices";

const page = vi.hoisted(() => ({ headers: new Headers() }));
vi.mock("next/headers", () => ({ headers: async () => page.headers }));

const SCHEMA = fs.readFileSync(path.join(__dirname, "..", "..", "schema.sql"), "utf8");

const TWO_USERS = `
INSERT INTO users (id, email, name) VALUES (7, 'ada@example.com', 'Ada'), (8, 'grace@example.com', 'Grace');
INSERT INTO customers (id, owner_id, name, email) VALUES (1, 7, 'Northwind <Ltd>', 'n@example.com'), (2, 8, 'Contoso', 'c@example.com');
INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES
  (1, 7, 1, 'sent', 153450, 1790000001000), (2, 8, 2, 'draft', 500, 1790000002000), (3, 7, 1, 'draft', 0, 1790000003000);
INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES
  (5, 1, 'Design', 2, 15000), (6, 1, 'Build', 1, 123450), (7, 2, 'Hosting', 1, 500);
`;

const signedIn = (actor: number | null): Record<string, string> => (actor === null ? {} : { "x-kumi-actor": `${actor}:user` });
const params = (id: number) => ({ params: Promise.resolve({ id: String(id) }) });

function setup(seed = TWO_USERS) {
  const db = open(":memory:");
  db.exec(SCHEMA);
  db.exec(seed);
  setDatabase(db);
  const get = (url: string, actor: number | null) => new NextRequest(`http://test${url}`, { headers: { accept: "application/json", ...signedIn(actor) } });
  return {
    /** One value straight from the database, to see what a request left behind. */
    value: (sql: string) => db.prepare(sql).pluck().get(),
    invoice: (id: number, actor: number | null) => invoiceJson(get(`/invoices/${id}`, actor), params(id)),
    list: (query: string, actor: number | null) => list(get(`/invoices${query}`, actor)),
    /** The page's HTML; rejects with the interrupt (notFound) the page stopped with. */
    async page(id: number, actor: number | null) {
      page.headers = new Headers({ accept: "text/html", ...signedIn(actor) });
      return renderToStaticMarkup(await InvoicePage({ ...params(id), searchParams: Promise.resolve({}) }));
    },
    addLine: (id: number, actor: number, body: unknown) =>
      addLineTo(new NextRequest(`http://test/invoices/${id}/lines`, { method: "POST", headers: { "content-type": "application/json", ...signedIn(actor) }, body: JSON.stringify(body) }), params(id)),
  };
}

test("ping answers without a caller", async () => {
  const res = ping();
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"ok":true}');
});

test("the invoice as JSON has the invoice, the customer and the lines with computed amounts", async () => {
  const res = await setup().invoice(1, 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe(
    '{"invoice":{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>","customer_email":"n@example.com"},"lines":[{"id":5,"description":"Design","quantity":2,"unit_price":15000,"amount":30000},{"id":6,"description":"Build","quantity":1,"unit_price":123450,"amount":123450}]}',
  );
});

test("another user's invoice is not found", async () => {
  const t = setup();
  const res = await t.invoice(2, 7);
  expect(res.status).toBe(404);
  expect((await res.json()).error).toBe("not_found");
  await expect(t.page(2, 7)).rejects.toMatchObject({ digest: "NEXT_HTTP_ERROR_FALLBACK;404" });
});

test("a signed-out caller gets 401", async () => {
  const t = setup();
  expect((await t.invoice(1, null)).status).toBe(401);
  expect(t.list("", null).status).toBe(401);
  // Not here: the page signed out. unauthorized() works only inside a Next.js build (README.md, "Tests").
});

test("the invoice page escapes the customer name and shows the total as money", async () => {
  const html = await setup().page(1, 7);
  expect(html).toContain("Northwind &lt;Ltd&gt;");
  expect(html).toContain('<th class="num">1,534.50</th>');
  expect(html).toContain('<td>Build</td><td class="num">1</td><td class="num">1,234.50</td><td class="num">1,234.50</td>');
});

test("the list returns only the caller's invoices, newest first", async () => {
  const res = setup().list("", 7);
  expect(res.status).toBe(200);
  expect(await res.text()).toBe(
    '{"invoices":[{"id":3,"status":"draft","total":0,"created_ms":1790000003000,"customer_name":"Northwind <Ltd>"},{"id":1,"status":"sent","total":153450,"created_ms":1790000001000,"customer_name":"Northwind <Ltd>"}]}',
  );
});

test("the list respects limit and rejects limits out of range", async () => {
  const t = setup();
  const res = t.list("?limit=1", 7);
  expect(res.status).toBe(200);
  expect((await res.json()).invoices.map((invoice: { id: number }) => invoice.id)).toEqual([3]);
  expect(t.list("?limit=0", 7).status).toBe(422);
  expect(t.list("?limit=1000", 7).status).toBe(422);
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
  expect((await res.json()).error).toBe("not_found");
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
    expect(res.status, JSON.stringify(body)).toBe(422);
    expect((await res.json()).error).toBe("invalid");
  }
  expect(t.value("SELECT COUNT(*) FROM lines")).toBe(3);
});

test("a failure after the insert leaves no line and the old total", async () => {
  const t = setup(`${TWO_USERS} CREATE TRIGGER total_fails BEFORE UPDATE ON invoices BEGIN SELECT RAISE(ABORT, 'forced by the test'); END;`);
  // Next.js answers an error a Route Handler throws with 500; called as a function, the handler rejects.
  await expect(t.addLine(1, 7, { description: "Test", quantity: 1, unit_price: 100 })).rejects.toThrow("forced by the test");
  expect(t.value("SELECT COUNT(*) FROM lines")).toBe(3);
  expect(t.value("SELECT total FROM invoices WHERE id = 1")).toBe(153450);
});
