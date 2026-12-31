import type { Metadata } from "next";
import { Problem } from "@/components/problem";

export const metadata: Metadata = { title: "Not found" };

export default function NotFound() {
  return <Problem title="Not found" message="This page does not exist." />;
}
