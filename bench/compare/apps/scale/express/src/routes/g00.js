const express = require("express");
const { requireActor } = require("../auth");
const { inRange, isText, invalid, notFound } = require("../validate");

const MAX_NOTE = 200;

/** The routes under /g00, on the given database. */
function g00(db) {
  const router = express.Router();
  router.use(requireActor);

  // POST /g00/s000/:id: adjust a row in invoices and post the change to the ledger.
  const S000_MIN_AMOUNT = -1000;
  const S000_MAX_AMOUNT = 100000; // bench-edit
  const s000Row = db.prepare("SELECT id, amount FROM invoices WHERE id = ? AND owner_id = ?");
  const s000SetAmount = db.prepare("UPDATE invoices SET amount = ? WHERE id = ?");
  const s000Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('invoices', ?, ?, ?)");
  const s000Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = 'invoices' AND ref_id = ?").pluck();
  const s000 = db.transaction((id, owner, input) => {
    const row = s000Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s000SetAmount.run(total, row.id);
    s000Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s000Entries.get(row.id) };
  });
  router.post("/s000/:id", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { amount, note } = req.body ?? {};
    if (!inRange(amount, S000_MIN_AMOUNT, S000_MAX_AMOUNT)) return invalid(res, `amount: must be from ${S000_MIN_AMOUNT} to ${S000_MAX_AMOUNT}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${MAX_NOTE} characters`);
    if (amount === 0) return res.status(422).json({ error: "zero_amount", message: "The change must not be zero." });
    const adjusted = s000.immediate(Number(req.params.id), req.actor, { amount, note });
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  });

  // POST /g00/s001/:id: adjust a row in contracts and post the change to the ledger.
  const S001_MIN_AMOUNT = -1001;
  const S001_MAX_AMOUNT = 100001;
  const s001Row = db.prepare("SELECT id, amount FROM contracts WHERE id = ? AND owner_id = ?");
  const s001SetAmount = db.prepare("UPDATE contracts SET amount = ? WHERE id = ?");
  const s001Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('contracts', ?, ?, ?)");
  const s001Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = 'contracts' AND ref_id = ?").pluck();
  const s001 = db.transaction((id, owner, input) => {
    const row = s001Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s001SetAmount.run(total, row.id);
    s001Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s001Entries.get(row.id) };
  });
  router.post("/s001/:id", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { amount, note } = req.body ?? {};
    if (!inRange(amount, S001_MIN_AMOUNT, S001_MAX_AMOUNT)) return invalid(res, `amount: must be from ${S001_MIN_AMOUNT} to ${S001_MAX_AMOUNT}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${MAX_NOTE} characters`);
    if (amount === 0) return res.status(422).json({ error: "zero_amount", message: "The change must not be zero." });
    const adjusted = s001.immediate(Number(req.params.id), req.actor, { amount, note });
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  });

  // POST /g00/s002/:id: adjust a row in customers and post the change to the ledger.
  const S002_MIN_AMOUNT = -1002;
  const S002_MAX_AMOUNT = 100002;
  const s002Row = db.prepare("SELECT id, amount FROM customers WHERE id = ? AND owner_id = ?");
  const s002SetAmount = db.prepare("UPDATE customers SET amount = ? WHERE id = ?");
  const s002Post = db.prepare("INSERT INTO ledger (source, ref_id, amount, note) VALUES ('customers', ?, ?, ?)");
  const s002Entries = db.prepare("SELECT COUNT(*) FROM ledger WHERE source = 'customers' AND ref_id = ?").pluck();
  const s002 = db.transaction((id, owner, input) => {
    const row = s002Row.get(id, owner);
    if (!row) return null;
    const total = row.amount + input.amount;
    s002SetAmount.run(total, row.id);
    s002Post.run(row.id, input.amount, input.note);
    return { id: row.id, total, entries: s002Entries.get(row.id) };
  });
  router.post("/s002/:id", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { amount, note } = req.body ?? {};
    if (!inRange(amount, S002_MIN_AMOUNT, S002_MAX_AMOUNT)) return invalid(res, `amount: must be from ${S002_MIN_AMOUNT} to ${S002_MAX_AMOUNT}`);
    if (!isText(note, MAX_NOTE)) return invalid(res, `note: must be text of at most ${MAX_NOTE} characters`);
    if (amount === 0) return res.status(422).json({ error: "zero_amount", message: "The change must not be zero." });
    const adjusted = s002.immediate(Number(req.params.id), req.actor, { amount, note });
    if (!adjusted) return notFound(res);
    res.json(adjusted);
  });

  return router;
}

module.exports = g00;
