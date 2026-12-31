import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Card } from "@/components/card";
import { Pages } from "@/components/pages";
import { paging, site } from "@/lib/site";

export async function generateMetadata({ searchParams }: PageProps<"/">): Promise<Metadata> {
  const { page } = await searchParams;
  return typeof page === "string" && /^[0-9]+$/.test(page) && Number(page) > 1 ? { title: { absolute: `Field Notes, page ${Number(page)}` } } : {};
}

/** The listing: the newest articles, 20 to a page. */
export default async function Home({ searchParams }: PageProps<"/">) {
  const where = paging("/", (await searchParams).page, site().countArticles());
  if (!where) notFound();
  return (
    <>
      <h1>Latest articles</h1>
      {site()
        .listArticles(where.page)
        .map((card) => (
          <Card key={card.id} card={card} />
        ))}
      <Pages where={where} />
    </>
  );
}
