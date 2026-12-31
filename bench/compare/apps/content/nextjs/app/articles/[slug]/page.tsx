import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { Tags } from "@/components/card";
import { articleBySlug, date, site } from "@/lib/site";

export async function generateMetadata({ params }: PageProps<"/articles/[slug]">): Promise<Metadata> {
  const article = articleBySlug((await params).slug);
  return article ? { title: article.title } : {};
}

/** One article, its author and the author's other articles. */
export default async function ArticlePage({ params }: PageProps<"/articles/[slug]">) {
  const article = articleBySlug((await params).slug);
  if (!article) notFound();
  return (
    <>
      <article>
        <h1>{article.title}</h1>
        <p className="meta">{`${article.author_name} · ${date(article.published_ms)}`}</p>
        <Tags tags={site().tagsOfArticle(article.id)} />
        {article.body.split("\n\n").map((paragraph, i) => (
          <p key={i}>{paragraph}</p>
        ))}
      </article>
      <aside className="bio">
        <strong>{article.author_name}</strong>
        <p>{article.author_bio}</p>
      </aside>
      <h2>{`More by ${article.author_name}`}</h2>
      <ul className="more">
        {site()
          .moreByAuthor(article.author_id, article.id)
          .map((other) => (
            <li key={other.slug}>
              <Link href={`/articles/${other.slug}`}>{other.title}</Link>
            </li>
          ))}
      </ul>
    </>
  );
}
