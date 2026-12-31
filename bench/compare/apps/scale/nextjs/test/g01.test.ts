import { expect, test } from "vitest";
import { POST as s003 } from "@/app/g01/s003/[id]/route";
import { POST as s004 } from "@/app/g01/s004/[id]/route";
import { POST as s005 } from "@/app/g01/s005/[id]/route";
import { setup } from "./helpers";

test("s003 adds and posts", async () => {
  const t = setup("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s003, "/g01/s003/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"total":150,"entries":1}');
  expect(t.value("SELECT amount FROM products WHERE id = 1")).toBe(150);
});

test("s003 hides other owners", async () => {
  const t = setup("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post(s003, "/g01/s003/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("s003 rejects a zero change", async () => {
  const t = setup("INSERT INTO products (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s003, "/g01/s003/1", 7, { amount: 0, note: "a" });
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({ error: "zero_amount" });
});

test("s004 adds and posts", async () => {
  const t = setup("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s004, "/g01/s004/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"total":150,"entries":1}');
  expect(t.value("SELECT amount FROM orders WHERE id = 1")).toBe(150);
});

test("s004 hides other owners", async () => {
  const t = setup("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post(s004, "/g01/s004/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("s004 rejects a zero change", async () => {
  const t = setup("INSERT INTO orders (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s004, "/g01/s004/1", 7, { amount: 0, note: "a" });
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({ error: "zero_amount" });
});

test("s005 adds and posts", async () => {
  const t = setup("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s005, "/g01/s005/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(200);
  expect(await res.text()).toBe('{"id":1,"total":150,"entries":1}');
  expect(t.value("SELECT amount FROM payments WHERE id = 1")).toBe(150);
});

test("s005 hides other owners", async () => {
  const t = setup("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post(s005, "/g01/s005/1", 7, { amount: 50, note: "a" });
  expect(res.status).toBe(404);
  expect(await res.json()).toMatchObject({ error: "not_found" });
});

test("s005 rejects a zero change", async () => {
  const t = setup("INSERT INTO payments (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post(s005, "/g01/s005/1", 7, { amount: 0, note: "a" });
  expect(res.status).toBe(422);
  expect(await res.json()).toMatchObject({ error: "zero_amount" });
});
