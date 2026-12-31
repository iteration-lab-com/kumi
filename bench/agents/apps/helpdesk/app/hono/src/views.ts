import { html } from "hono/html";
import type { Reply, Ticket } from "./tickets";

export const layout = (title: string, content: unknown) => html`<!doctype html>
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

export const ticketPage = (ticket: Ticket, replies: Reply[]) =>
  layout(
    "Ticket",
    html`<h1>Ticket #${ticket.id}: ${ticket.subject}</h1>
<p><span class="status">${ticket.status}</span> <span class="priority">${ticket.priority}</span></p>
<p>From ${ticket.customer_name}, ${ticket.assignee_name ? `assigned to ${ticket.assignee_name}` : "not assigned"}</p>
<p>${ticket.body}</p>
<ul>
${replies.map(
  (reply) =>
    html`<li><b>${reply.author_name}</b>${reply.internal ? html` <i>internal note</i>` : ""}: ${reply.body}</li>
`,
)}</ul>`,
  );
