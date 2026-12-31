import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // A self-contained server in .next/standalone, started with `node server.js`.
  output: "standalone",
  // This folder is the whole project, whatever lies above it in a checkout.
  outputFileTracingRoot: import.meta.dirname,
  turbopack: { root: import.meta.dirname },
  // Loaded by Node from node_modules instead of being bundled: the queue keeps its manager in a module,
  // which must be the same one for instrumentation.ts and for the Route Handlers.
  serverExternalPackages: ["@boringnode/queue", "knex", "nodemailer"],
};

export default nextConfig;
