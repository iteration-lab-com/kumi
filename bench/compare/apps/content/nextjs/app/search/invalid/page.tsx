import type { Metadata } from "next";
import { Problem } from "@/components/problem";

export const metadata: Metadata = { title: "Invalid" };
// Rendered for every request, like every other page of the site, and not once at build time.
export const dynamic = "force-dynamic";

/** What proxy.ts answers, with status 422, for a search that cannot be made. */
export default function InvalidSearch() {
  return <Problem title="Invalid" message="Search for 1 to 40 letters, digits and spaces." />;
}
