import { HeadContent, Link, Outlet, Scripts, createRootRoute } from "@tanstack/react-router";
import type { ReactNode } from "react";
import "../index.css";

export const Route = createRootRoute({
  notFoundComponent: NotFound,
  head: () => ({
    meta: [
      { charSet: "utf-8" },
      { name: "viewport", content: "width=device-width, initial-scale=1.0" },
      {
        name: "description",
        content: "A cross-platform screen capture utility by Jose Valerio.",
      },
      { property: "og:site_name", content: "Captures" },
      { property: "og:type", content: "website" },
      { property: "og:url", content: "https://captur.es" },
      { property: "og:title", content: "Captures" },
      {
        property: "og:description",
        content: "A cross-platform screen capture utility by Jose Valerio.",
      },
      { property: "og:image", content: "https://captur.es/favicon.png" },
      { name: "twitter:card", content: "summary_large_image" },
      { name: "twitter:image", content: "https://captur.es/favicon.png" },
      { name: "theme-color", content: "#0c0c0e" },
      { title: "Captures" },
    ],
    links: [
      { rel: "canonical", href: "https://captur.es" },
      // The weights above the fold; fetched before layout asks for them, so
      // the swap from the fallback font is less likely to shift the page.
      ...["Regular", "Medium", "SemiBold"].map((weight) => ({
        rel: "preload",
        href: `/fonts/Figtree-${weight}.woff2`,
        as: "font",
        type: "font/woff2",
        crossOrigin: "anonymous" as const,
      })),
      { rel: "icon", type: "image/png", href: "/favicon.png" },
      { rel: "icon", type: "image/svg+xml", href: "/icon.svg" },
    ],
  }),
  component: RootComponent,
});

function RootComponent() {
  return (
    <RootDocument>
      <Outlet />
    </RootDocument>
  );
}

function NotFound() {
  return (
    <main className="mx-auto flex min-h-dvh w-full max-w-xl flex-col justify-center px-6">
      <p className="text-sm text-ink-muted">404</p>
      <h1 className="mt-2 text-2xl font-medium tracking-tight text-ink">Page not found</h1>
      <p className="mt-3 text-sm leading-relaxed text-ink-muted">This page doesn’t exist.</p>
      <Link to="/" className="mt-6 font-semibold text-ink underline-offset-4 hover:underline">
        Back to Captures
      </Link>
    </main>
  );
}

function RootDocument({ children }: Readonly<{ children: ReactNode }>) {
  return (
    <html lang="en" style={{ colorScheme: "dark", backgroundColor: "#0c0c0e" }}>
      <head>
        <HeadContent />
      </head>
      <body>
        {children}
        <Scripts />
      </body>
    </html>
  );
}
