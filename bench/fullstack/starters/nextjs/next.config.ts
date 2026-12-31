import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // A self-contained server in .next/standalone, started with `node server.js`.
  output: "standalone",
  // This folder is the whole project, whatever lies above it in a checkout.
  outputFileTracingRoot: import.meta.dirname,
  turbopack: { root: import.meta.dirname },
  // forbidden() and unauthorized(), for a page that has to answer 403 or 401.
  experimental: { authInterrupts: true },
};

export default nextConfig;
