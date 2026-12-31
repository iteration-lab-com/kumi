// Create the queue's tables in the database named in DB: `node src/migrate.js`, once per database.
import { open } from "./db.js";
import { migrate } from "./queue.js";

const db = open(process.env.DB || "compare.db");
await migrate(db);
await db.destroy();
