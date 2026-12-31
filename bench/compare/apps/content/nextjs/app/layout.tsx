import type { Metadata } from "next";
import Link from "next/link";

export const metadata: Metadata = { title: { default: "Field Notes", template: "%s | Field Notes" } };

const NAV = ["Architecture", "Bicycles", "Cartography", "Design", "Economics"];

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html lang="en">
      <head>
        {/* The shared stylesheet, served unchanged from public/. An imported stylesheet would be minified. */}
        {/* eslint-disable-next-line @next/next/no-css-tags */}
        <link rel="stylesheet" href="/site.css" />
      </head>
      <body>
        <header className="site-header">
          <div>
            <Link className="site-name" href="/">
              Field Notes
            </Link>
            <nav>
              {NAV.map((name) => (
                <Link key={name} href={`/tags/${name.toLowerCase()}`}>
                  {name}
                </Link>
              )).flatMap((link, i) => (i ? [" ", link] : [link]))}
            </nav>
            <form action="/search" method="get">
              <input type="text" name="q" aria-label="Search articles" /> <button>Search</button>
            </form>
          </div>
        </header>
        <main>{children}</main>
        <footer className="site-footer">
          <div>Field Notes: a made-up site for measuring web frameworks.</div>
        </footer>
      </body>
    </html>
  );
}
