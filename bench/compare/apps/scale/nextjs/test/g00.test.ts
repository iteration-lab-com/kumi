import { expect, test } from "vitest";
import { POST as s000 } from "@/app/g00/s000/[id]/route";
import { POST as s001 } from "@/app/g00/s001/[id]/route";
import { POST as s002 } from "@/app/g00/s002/[id]/route";
import { setup } from "./helpers";

test("s000 adds and posts", async () => {
  const t = setup("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s000, "/g00/s000/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"total":150,"entries":1}');
  expect(t.value("SELECT amount FROM invoices WHERE id = 1")).toBe(150);
});

test("s000 hides other owners", async () => {
  const t = setup("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post(s000, "/g00/s000/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("s000 rejects a zero change", async () => {
  const t = setup("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s000, "/g00/s000/1", 7, { amount: 0, note: "a" });
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({ error: "zero_amount" });
});

test("s001 adds and posts", async () => {
  const t = setup("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s001, "/g00/s001/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"total":150,"entries":1}');
  expect(t.value("SELECT amount FROM contracts WHERE id = 1")).toBe(150);
});

test("s001 hides other owners", async () => {
  const t = setup("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post(s001, "/g00/s001/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("s001 rejects a zero change", async () => {
  const t = setup("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s001, "/g00/s001/1", 7, { amount: 0, note: "a" });
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({ error: "zero_amount" });
});

test("s002 adds and posts", async () => {
  const t = setup("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s002, "/g00/s002/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"total":150,"entries":1}');
  expect(t.value("SELECT amount FROM customers WHERE id = 1")).toBe(150);
});

test("s002 hides other owners", async () => {
  const t = setup("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post(s002, "/g00/s002/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("s002 rejects a zero change", async () => {
  const t = setup("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s002, "/g00/s002/1", 7, { amount: 0, note: "a" });
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({ error: "zero_amount" });
});
