import type { Metadata } from "next";
import { headers } from "next/headers";
import { notFound, unauthorized } from "next/navigation";
import { actorOf } from "@/lib/auth";
import { boards } from "@/lib/boards";
import { LiveBoard } from "./live-board";

export async function generateMetadata({ params }: PageProps<"/boards/[id]">): Promise<Metadata> {
  const found = boards().find((await params).id);
  return found ? { title: found.board.name } : {};
}

/** The board as a page: rendered here with its tasks, then kept up to date in the browser by LiveBoard. */
export default async function BoardPage({ params }: PageProps<"/boards/[id]">) {
  if (actorOf(await headers()) === null) unauthorized();
  const found = boards().find((await params).id);
  if (!found) notFound();
  return (
    <>
      <h1>{found.board.name}</h1>
      <LiveBoard board={found.board.id} tasks={found.tasks} />
    </>
  );
}
