import Link from "next/link";
import type { Where } from "@/lib/site";

/** Newer, "Page N of M", Older. */
export function Pages({ where }: { where: Where }) {
  return (
    <nav className="pages">
      {where.page > 1 ? (
        <Link href={`${where.base}?page=${where.page - 1}`} rel="prev">
          Newer
        </Link>
      ) : (
        <span />
      )}{" "}
      <span className="count">{`Page ${where.page} of ${where.pages}`}</span>{" "}
      {where.page < where.pages ? (
        <Link href={`${where.base}?page=${where.page + 1}`} rel="next">
          Older
        </Link>
      ) : (
        <span />
      )}
    </nav>
  );
}
