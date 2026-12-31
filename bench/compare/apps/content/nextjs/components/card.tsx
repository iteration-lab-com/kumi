import Link from "next/link";
import { date, type Card as CardRow, type Tag } from "@/lib/site";

export function Tags({ tags }: { tags: Tag[] }) {
  return (
    <ul className="tags">
      {tags.map((tag) => (
        <li key={tag.slug}>
          <Link href={`/tags/${tag.slug}`}>{tag.name}</Link>
        </li>
      ))}
    </ul>
  );
}

/** An article as it appears in a list. */
export function Card({ card }: { card: CardRow }) {
  return (
    <article className="card">
      <h2>
        <Link href={`/articles/${card.slug}`}>{card.title}</Link>
      </h2>
      <p className="meta">{`${card.author_name} · ${date(card.published_ms)}`}</p>
      <p>{card.summary}</p>
      <Tags tags={card.tags} />
    </article>
  );
}
