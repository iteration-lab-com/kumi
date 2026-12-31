import Link from "next/link";

/** What an error page shows in <main>. */
export function Problem({ title, message }: { title: string; message: string }) {
  return (
    <>
      <h1>{title}</h1>
      <p className="empty">
        {message} <Link href="/">Back to the first page</Link>
      </p>
    </>
  );
}
