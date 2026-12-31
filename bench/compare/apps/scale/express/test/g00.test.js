const assert = require("node:assert/strict");
const { test } = require("node:test");
const { setup } = require("../support/setup");

test("s000 adds and posts", async () => {
  const t = setup("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g00/s000/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"total":150,"entries":1}');
  assert.equal(t.value("SELECT amount FROM invoices WHERE id = 1"), 150);
});

test("s000 hides other owners", async () => {
  const t = setup("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post("/g00/s000/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("s000 rejects a zero change", async () => {
  const t = setup("INSERT INTO invoices (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g00/s000/1", 7, { amount: 0, note: "a" });
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
});

test("s001 adds and posts", async () => {
  const t = setup("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g00/s001/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"total":150,"entries":1}');
  assert.equal(t.value("SELECT amount FROM contracts WHERE id = 1"), 150);
});

test("s001 hides other owners", async () => {
  const t = setup("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post("/g00/s001/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("s001 rejects a zero change", async () => {
  const t = setup("INSERT INTO contracts (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g00/s001/1", 7, { amount: 0, note: "a" });
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
});

test("s002 adds and posts", async () => {
  const t = setup("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g00/s002/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 200);
  assert.equal(res.text, '{"id":1,"total":150,"entries":1}');
  assert.equal(t.value("SELECT amount FROM customers WHERE id = 1"), 150);
});

test("s002 hides other owners", async () => {
  const t = setup("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 8, 100, 'x')");
  const res = await t.post("/g00/s002/1", 7, { amount: 50, note: "a" });
  assert.equal(res.status, 404);
  assert.equal(res.body.error, "not_found");
});

test("s002 rejects a zero change", async () => {
  const t = setup("INSERT INTO customers (id, owner_id, amount, note) VALUES (1, 7, 100, 'x')");
  const res = await t.post("/g00/s002/1", 7, { amount: 0, note: "a" });
  assert.equal(res.status, 422);
  assert.equal(res.body.error, "zero_amount");
});
