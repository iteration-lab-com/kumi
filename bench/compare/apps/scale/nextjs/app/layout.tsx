// The app has no pages, only Route Handlers; Next.js asks for a root layout all the same.
export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html lang="en">
      <body>{children}</body>
    </html>
  );
}
