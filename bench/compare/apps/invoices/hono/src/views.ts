import { html } from "hono/html";
import type { Invoice, Line } from "./invoices";

const format = new Intl.NumberFormat("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });

/** Integer cents as `1,234.50`. */
const money = (cents: number) => format.format(cents / 100);

const layout = (title: string, content: unknown) => html`<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${title}</title>
</head>
<body>
<main>
${content}
</main>
</body>
</html>
`;

export const invoicePage = (invoice: Invoice, lines: Line[]) =>
  layout(
    "Invoice",
    html`<h1>Invoice #${invoice.id} <span class="status">${invoice.status}</span></h1>
<p>${invoice.customer_name} <span class="muted">${invoice.customer_email}</span></p>
<table>
<tr><th>Description</th><th class="num">Qty</th><th class="num">Unit</th><th class="num">Amount</th></tr>
${lines.map(
  (line) =>
    html`<tr><td>${line.description}</td><td class="num">${line.quantity}</td><td class="num">${money(line.unit_price)}</td><td class="num">${money(line.amount)}</td></tr>
`,
)}<tr><th colspan="3">Total</th><th class="num">${money(invoice.total)}</th></tr>
</table>`,
  );
