import { open, type Db } from "./db";

export type Invoice = { id: number; status: string; total: number; created_ms: number; customer_name: string; customer_email: string };
export type Line = { id: number; description: string; quantity: number; unit_price: number; amount: number };
export type ListedInvoice = Omit<Invoice, "customer_email">;
export type NewLine = { description: string; quantity: number; unit_price: number };

/** The invoice queries on one database: statements prepared once, reused for every request. */
function invoicesOn(db: Db) {
  const findInvoice = db.prepare<[string, number], Invoice>(
    `SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms,
            customers.name AS customer_name, customers.email AS customer_email
     FROM invoices JOIN customers ON customers.id = invoices.customer_id
     WHERE invoices.id = ? AND invoices.owner_id = ?`,
  );
  const findLines = db.prepare<[number], Line>(
    `SELECT id, description, quantity, unit_price, quantity * unit_price AS amount
     FROM lines WHERE invoice_id = ? ORDER BY id`,
  );
  const listInvoices = db.prepare<[number, number], ListedInvoice>(
    `SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name AS customer_name
     FROM invoices JOIN customers ON customers.id = invoices.customer_id
     WHERE invoices.owner_id = ? ORDER BY invoices.id DESC LIMIT ?`,
  );
  const ownInvoice = db.prepare<[number, number], { id: number }>("SELECT id FROM invoices WHERE id = ? AND owner_id = ?");
  const insertLine = db.prepare<[number, string, number, number]>("INSERT INTO lines (invoice_id, description, quantity, unit_price) VALUES (?, ?, ?, ?)");
  const updateTotal = db.prepare<[number], { total: number }>(
    `UPDATE invoices SET total = (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines
     WHERE lines.invoice_id = invoices.id) WHERE id = ? RETURNING total`,
  );
  const addLine = db.transaction((id: number, owner: number, line: NewLine) => {
    if (!ownInvoice.get(id, owner)) return null;
    const line_id = insertLine.run(id, line.description, line.quantity, line.unit_price).lastInsertRowid;
    const { total } = updateTotal.get(id)!;
    return { id, line_id, total };
  });

  return {
    /** The caller's invoice with its lines, or null: another user's invoice does not exist for the caller. */
    find(id: string, owner: number) {
      if (!/^\d+$/.test(id)) return null;
      const invoice = findInvoice.get(id, owner);
      return invoice ? { invoice, lines: findLines.all(invoice.id) } : null;
    },
    list: (owner: number, limit: number) => listInvoices.all(owner, limit),
    /** In one transaction: find the invoice, insert the line, set the total to the sum of the lines. */
    addLine: (id: number, owner: number, line: NewLine) => addLine.immediate(id, owner, line),
  };
}

let current: ReturnType<typeof invoicesOn> | undefined;

/** The queries on the app's database (`DB`), opened at the first request that needs it. */
export function invoices() {
  return (current ??= invoicesOn(open(process.env.DB ?? "compare.db")));
}

/** Point the app at another database: the tests give every test its own. */
export function setDatabase(db: Db) {
  current = invoicesOn(db);
}
