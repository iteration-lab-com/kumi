const express = require("express");
const { requireActor } = require("./auth");

const MAX_DESCRIPTION = 200;
const MAX_QUANTITY = 1000;
const MAX_UNIT_PRICE = 10000000; // bench-edit

const inRange = (value, min, max) => Number.isInteger(value) && value >= min && value <= max;
const invalid = (res, message) => res.status(422).json({ error: "invalid", message });
const notFound = (res) => res.status(404).json({ error: "not_found", message: "Not found." });

/** The routes under /invoices, on the given database. */
function invoices(db) {
  const router = express.Router();
  router.use(requireActor);

  const findInvoice = db.prepare(
    `SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms,
            customers.name AS customer_name, customers.email AS customer_email
     FROM invoices JOIN customers ON customers.id = invoices.customer_id
     WHERE invoices.id = ? AND invoices.owner_id = ?`,
  );
  const findLines = db.prepare(
    `SELECT id, description, quantity, unit_price, quantity * unit_price AS amount
     FROM lines WHERE invoice_id = ? ORDER BY id`,
  );
  const listInvoices = db.prepare(
    `SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name AS customer_name
     FROM invoices JOIN customers ON customers.id = invoices.customer_id
     WHERE invoices.owner_id = ? ORDER BY invoices.id DESC LIMIT ?`,
  );
  const ownInvoice = db.prepare("SELECT id FROM invoices WHERE id = ? AND owner_id = ?");
  const insertLine = db.prepare("INSERT INTO lines (invoice_id, description, quantity, unit_price) VALUES (?, ?, ?, ?)");
  const updateTotal = db.prepare(
    `UPDATE invoices SET total = (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines
     WHERE lines.invoice_id = invoices.id) WHERE id = ? RETURNING total`,
  );
  const addLine = db.transaction((id, owner, line) => {
    if (!ownInvoice.get(id, owner)) return null;
    const line_id = insertLine.run(id, line.description, line.quantity, line.unit_price).lastInsertRowid;
    const { total } = updateTotal.get(id);
    return { id, line_id, total };
  });

  router.get("/", (req, res) => {
    const { limit = "20" } = req.query;
    if (typeof limit !== "string" || !/^\d+$/.test(limit) || !inRange(Number(limit), 1, 100)) {
      return invalid(res, "limit: must be from 1 to 100");
    }
    res.json({ invoices: listInvoices.all(req.actor, Number(limit)) });
  });

  router.get("/:id", (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const invoice = findInvoice.get(req.params.id, req.actor);
    if (!invoice) return notFound(res);
    const lines = findLines.all(invoice.id);
    res.format({
      json: () => res.json({ invoice, lines }),
      html: () => res.render("invoice", { invoice, lines }),
    });
  });

  router.post("/:id/lines", express.json(), (req, res) => {
    if (!/^\d+$/.test(req.params.id)) return notFound(res);
    const { description, quantity, unit_price } = req.body ?? {};
    const trimmed = typeof description === "string" ? description.trim() : "";
    if (trimmed === "" || [...trimmed].length > MAX_DESCRIPTION) return invalid(res, `description: must be 1 to ${MAX_DESCRIPTION} characters`);
    if (!inRange(quantity, 1, MAX_QUANTITY)) return invalid(res, `quantity: must be from 1 to ${MAX_QUANTITY}`);
    if (!inRange(unit_price, 0, MAX_UNIT_PRICE)) return invalid(res, `unit_price: must be from 0 to ${MAX_UNIT_PRICE}`);
    const added = addLine.immediate(Number(req.params.id), req.actor, { description: trimmed, quantity, unit_price });
    if (!added) return notFound(res);
    res.json(added);
  });

  return router;
}

module.exports = invoices;
