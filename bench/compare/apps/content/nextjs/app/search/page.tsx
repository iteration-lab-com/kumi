import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Card } from "@/components/card";
import { searchQuery } from "@/lib/search";
import { site } from "@/lib/site";

const query = async (searchParams: PageProps<"/search">["searchParams"]) => {
  const { q } = await searchParams;
  return searchQuery(typeof q === "string" ? q : null);
};

export async function generateMetadata({ searchParams }: PageProps<"/search">): Promise<Metadata> {
  return { title: `Search: ${await query(searchParams)}` };
}

/** Articles whose title starts with `q`. proxy.ts has answered every `q` that cannot be searched for. */
export default async function SearchPage({ searchParams }: PageProps<"/search">) {
  const q = await query(searchParams);
  if (q === null) notFound();
  const cards = site().search(q);
  return (
    <>
      <h1>{`Search: ${q}`}</h1>
      {cards.map((card) => (
        <Card key={card.id} card={card} />
      ))}
      {cards.length === 0 && <p className="empty">No articles.</p>}
    </>
  );
}
