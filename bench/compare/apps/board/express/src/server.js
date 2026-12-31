const { createApp } = require("./app");
const { open } = require("./db");

const db = open(process.env.DB || "compare.db");
const port = Number(process.env.PORT || 3000);
const server = createApp(db).listen(port, "127.0.0.1", () => console.log(`listening on http://127.0.0.1:${port}`));

process.on("SIGTERM", () => {
  server.close(() => {
    db.close();
    process.exit(0);
  });
  // An event stream never ends by itself: without this the server would wait for the open pages for ever.
  server.closeAllConnections();
});
