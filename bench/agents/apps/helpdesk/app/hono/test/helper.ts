import { createApp } from "../src/app";
import { open } from "../src/db";
import { migrate } from "../src/migrate";

// Organization 1 has admin 1, agents 2 and 3, customers 4 and 5; organization 2 has agent 6 and customer 7.
const DESK = `
INSERT INTO organizations (id, name) VALUES (1, 'Northwind'), (2, 'Contoso');
INSERT INTO users (id, org_id, email, name, role) VALUES
  (1, 1, 'ada@example.com', 'Ada', 'admin'), (2, 1, 'grace@example.com', 'Grace', 'agent'), (3, 1, 'alan@example.com', 'Alan', 'agent'),
  (4, 1, 'carl@example.com', 'Carl <Ltd>', 'customer'), (5, 1, 'dora@example.com', 'Dora', 'customer'),
  (6, 2, 'eve@example.com', 'Eve', 'agent'), (7, 2, 'finn@example.com', 'Finn', 'customer');
INSERT INTO tickets (id, org_id, customer_id, assignee_id, subject, body, status, priority, created_at, updated_at) VALUES
  (1, 1, 4, 2, 'Cannot sign in', 'The page says <no>.', 'open', 'normal', 1790000001000, 1790000004000),
  (2, 1, 5, NULL, 'Wrong amount', 'It is too high.', 'open', 'low', 1790000002000, 1790000002000),
  (3, 1, 4, 3, 'Old question', 'Answered.', 'closed', 'high', 1790000003000, 1790000003000),
  (4, 2, 7, 6, 'Export stops', 'After ten rows.', 'open', 'urgent', 1790000004000, 1790000004000);
INSERT INTO replies (id, ticket_id, author_id, body, internal, created_at) VALUES
  (1, 1, 4, 'Since Monday.', 0, 1790000002000), (2, 1, 2, 'Seen before.', 1, 1790000003000), (3, 1, 2, 'Try again now.', 0, 1790000004000);
`;

/** The app on a fresh in-memory database, built by the migrations and filled with `seed`. */
export function setup(seed = DESK) {
  const db = open(":memory:");
  migrate(db);
  db.run(seed);
  const app = createApp(db);
  /** `actor` is the header's value, such as "2:agent"; null is signed out. */
  const send = (method: string, path: string, actor: string | null, body?: unknown, accept = "application/json") =>
    app.request(path, {
      method,
      headers: { Accept: accept, ...(actor ? { "x-kumi-actor": actor } : {}), ...(body === undefined ? {} : { "Content-Type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  return {
    db,
    /** One value straight from the database, to see what a request left behind. */
    value: (sql: string) => Object.values(db.query(sql).get() as Record<string, unknown>)[0],
    get: (path: string, actor: string | null, accept?: string) => send("GET", path, actor, undefined, accept),
    post: (path: string, actor: string | null, body?: unknown) => send("POST", path, actor, body),
    delete: (path: string, actor: string | null) => send("DELETE", path, actor),
  };
}

/** The JSON of an answer, for tests that look into it. */
export const json = async (res: Response | Promise<Response>): Promise<any> => (await res).json();
