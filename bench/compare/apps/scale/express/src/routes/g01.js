const express = require("express");
const { requireActor } = require("../auth");
const { inRange, isText, invalid, notFound } = require("../validate");

const MAX_NOTE = 200;

/** The routes under /g01, on the given database. */
function g01(db) {
  const router = express.Router();
  router.use(requireActor);

  // POST /g01/s003/:id: adjust a row in products and post the change to the ledger.
  const S003_MIN_AMOUNT = -1003;
  const S003_MAX_AMOUNT = 100003;
  const s003Row = db.prepare("SELECT id, amount FROM products WHERE id = ? AND owner_id = ?");
  const s003SetAmount = db.prepare("UPDATE products SET amount = ? WHERE id = ?");
  const s003Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('products', ?, ?, ?)");
  const s003Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = 'products' AND ref_id = ?").pluck();
  const s003 = db.transaction((id, owner, input) => {
    const row = s003Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s003SetAmount.run(total, row.id);
    s003Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s003Entries.get(row.id) };
  });
  router.post("/s003/:id", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { amount, note } = req.body ?? {};
    if (!inRange(amount, S003_MIN_AMOUNT, S003_MAX_AMOUNT)) return invalid(res, `amount: must be from ${S003_MIN_AMOUNT} to ${S003_MAX_AMOUNT}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${MAX_NOTE} characters`);
    if (amount === 0) return res.status(422).json({ error: "zero_amount", message: "The change must not be zero." });
    const adjusted = s003.immediate(Number(req.params.id), req.actor, { amount, note });
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  });

  // POST /g01/s004/:id: adjust a row in orders and post the change to the ledger.
  const S004_MIN_AMOUNT = -1004;
  const S004_MAX_AMOUNT = 100004;
  const s004Row = db.prepare("SELECT id, amount FROM orders WHERE id = ? AND owner_id = ?");
  const s004SetAmount = db.prepare("UPDATE orders SET amount = ? WHERE id = ?");
  const s004Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('orders', ?, ?, ?)");
  const s004Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = 'orders' AND ref_id = ?").pluck();
  const s004 = db.transaction((id, owner, input) => {
    const row = s004Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s004SetAmount.run(total, row.id);
    s004Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s004Entries.get(row.id) };
  });
  router.post("/s004/:id", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { amount, note } = req.body ?? {};
    if (!inRange(amount, S004_MIN_AMOUNT, S004_MAX_AMOUNT)) return invalid(res, `amount: must be from ${S004_MIN_AMOUNT} to ${S004_MAX_AMOUNT}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${MAX_NOTE} characters`);
    if (amount === 0) return res.status(422).json({ error: "zero_amount", message: "The change must not be zero." });
    const adjusted = s004.immediate(Number(req.params.id), req.actor, { amount, note });
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  });

  // POST /g01/s005/:id: adjust a row in payments and post the change to the ledger.
  const S005_MIN_AMOUNT = -1005;
  const S005_MAX_AMOUNT = 100005;
  const s005Row = db.prepare("SELECT id, amount FROM payments WHERE id = ? AND owner_id = ?");
  const s005SetAmount = db.prepare("UPDATE payments SET amount = ? WHERE id = ?");
  const s005Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('payments', ?, ?, ?)");
  const s005Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = 'payments' AND ref_id = ?").pluck();
  const s005 = db.transaction((id, owner, input) => {
    const row = s005Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s005SetAmount.run(total, row.id);
    s005Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s005Entries.get(row.id) };
  });
  router.post("/s005/:id", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { amount, note } = req.body ?? {};
    if (!inRange(amount, S005_MIN_AMOUNT, S005_MAX_AMOUNT)) return invalid(res, `amount: must be from ${S005_MIN_AMOUNT} to ${S005_MAX_AMOUNT}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${MAX_NOTE} characters`);
    if (amount === 0) return res.status(422).json({ error: "zero_amount", message: "The change must not be zero." });
    const adjusted = s005.immediate(Number(req.params.id), req.actor, { amount, note });
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  });

  return router;
}

module.exports = g01;
