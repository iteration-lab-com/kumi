import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // A self-contained server in .next/standalone, started with `node server.js`.
  output: "standalone",
  // This folder is the whole project, whatever lies above it in a checkout.
  outputFileTracingRoot: import.meta.dirname,
  turbopack: { root: import.meta.dirname },
  // unauthorized() and its 401 for the invoice page.
  experimental: { authInterrupts: true },
  // One address, two representations: a caller that asks for JSON gets the Route Handler, any other the page.
  async rewrites() {
    return [
      {
        source: "/invoices/:id",
        destination: "/api/invoices/:id",
        has: [{ type: "header", key: "accept", value: "(.*)application/json(.*)" }],
      },
    ];
  },
};

export default nextConfig;
