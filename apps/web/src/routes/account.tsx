import { Link, createFileRoute } from "@tanstack/react-router";

export const Route = createFileRoute("/account")({
  head: () => ({ meta: [{ title: "Account — Captures" }, { name: "robots", content: "noindex" }] }),
  component: AccountPage,
});

function AccountPage() {
  return (
    <main className="mx-auto flex min-h-dvh w-full max-w-xl flex-col justify-center px-6 py-12">
      <Link to="/" className="mb-10 text-sm text-ink-muted underline-offset-4 hover:underline">
        ← Captures
      </Link>
      <h1 className="text-3xl font-medium tracking-tight text-ink">Accounts</h1>
      <p className="mt-4 text-sm leading-relaxed text-ink-muted">
        Accounts aren’t available yet. Screenshots, GIFs, and recordings don’t need one.
      </p>
    </main>
  );
}
