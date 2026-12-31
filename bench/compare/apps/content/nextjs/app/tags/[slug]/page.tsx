import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Card } from "@/components/card";
import { Pages } from "@/components/pages";
import { paging, site, tagBySlug } from "@/lib/site";

export async function generateMetadata({ params }: PageProps<"/tags/[slug]">): Promise<Metadata> {
  const tag = tagBySlug((await params).slug);
  return tag ? { title: tag.name } : {};
}

/** The articles of one tag, 20 to a page. */
export default async function TagPage({ params, searchParams }: PageProps<"/tags/[slug]">) {
  const { slug } = await params;
  const tag = tagBySlug(slug);
  const where = tag && paging(`/tags/${slug}`, (await searchParams).page, tag.total);
  if (!tag || !where) notFound();
  return (
    <>
      <h1>{tag.name}</h1>
      <p className="meta">{tag.total === 1 ? "1 article" : `${tag.total} articles`}</p>
      {site()
        .listTagged(tag.id, where.page)
        .map((card) => (
          <Card key={card.id} card={card} />
        ))}
      <Pages where={where} />
    </>
  );
}
