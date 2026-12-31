import { headers } from "next/headers";
import { notFound, unauthorized } from "next/navigation";
import { actorOf } from "@/lib/auth";
import { invoices } from "@/lib/invoices";
import { money } from "@/lib/money";

/** The invoice as a page. */
export default async function InvoicePage({ params }: PageProps<"/invoices/[id]">) {
  const actor = actorOf(await headers());
  if (actor === null) unauthorized();
  const { id } = await params;
  const found = invoices().find(id, actor);
  if (!found) notFound();
  const { invoice, lines } = found;
  return (
    <>
      <h1>
        Invoice #{invoice.id} <span className="status">{invoice.status}</span>
      </h1>
      <p>
        {invoice.customer_name} <span className="muted">{invoice.customer_email}</span>
      </p>
      <table>
        <tbody>
          <tr>
            <th>Description</th>
            <th className="num">Qty</th>
            <th className="num">Unit</th>
            <th className="num">Amount</th>
          </tr>
          {lines.map((line) => (
            <tr key={line.id}>
              <td>{line.description}</td>
              <td className="num">{line.quantity}</td>
              <td className="num">{money(line.unit_price)}</td>
              <td className="num">{money(line.amount)}</td>
            </tr>
          ))}
          <tr>
            <th colSpan={3}>Total</th>
            <th className="num">{money(invoice.total)}</th>
          </tr>
        </tbody>
      </table>
    </>
  );
}
