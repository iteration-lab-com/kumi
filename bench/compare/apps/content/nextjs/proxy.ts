import { NextResponse, type NextRequest } from "next/server";
import { searchQuery } from "@/lib/search";
import { paging, site } from "@/lib/site";

export const config = { matcher: ["/", "/articles/:slug", "/tags/:slug", "/search"] };

/**
 * The statuses of the site. A page cannot choose one: when it has read the request, notFound() sends 404
 * with a document that only the browser's JavaScript fills in, and no page can answer 422. So what decides
 * a status is checked here, before the page, as the Next.js documentation says.
 */
export async function proxy(request: NextRequest) {
  const { pathname, searchParams } = request.nextUrl;
  if (pathname === "/search") {
    if (searchQuery(searchParams.get("q")) !== null) return NextResponse.next();
    // The page that says what a search may be, with the status it cannot give itself.
    const page = await fetch(new URL("/search/invalid", request.url));
    return new NextResponse(page.body, { status: 422, headers: { "content-type": page.headers.get("content-type") ?? "text/html; charset=utf-8" } });
  }
  return exists(pathname, searchParams.getAll("page")) ? NextResponse.next() : NextResponse.rewrite(new URL("/not-found", request.url));
}

/** Is there a page at this address? An address that is not rewritten to one no route has, which is answered by not-found.tsx with 404. */
function exists(pathname: string, pages: string[]) {
  if (pages.length > 1) return false;
  const page = pages[0];
  if (pathname === "/") return paging("/", page, site().countArticles()) !== null;
  const slug = decodeURIComponent(pathname.slice(pathname.indexOf("/", 1) + 1));
  if (pathname.startsWith("/articles/")) return site().articleExists(slug);
  const tag = site().findTag(slug);
  return tag !== undefined && paging(pathname, page, tag.total) !== null;
}
