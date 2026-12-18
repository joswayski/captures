import { tanstackStart } from "@tanstack/react-start/plugin/vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { nitro } from "nitro/vite";
import { defineConfig, searchForWorkspaceRoot, type Plugin } from "vite";
import { imagetools } from "vite-imagetools";
import { isDependencyUpdateTitle } from "./src/dependencyUpdates.ts";

const REPOSITORY = "joswayski/captures";
const CHANGE_COUNT = 10;
/** Fetch extra commits so Dependabot merges can be dropped without under-filling the list. */
const FETCH_COUNT = 30;

function githubRequestHeaders(): Record<string, string> {
  const token = process.env.GITHUB_TOKEN?.trim();

  return {
    Accept: "application/vnd.github+json",
    "User-Agent": "captures-web-build",
    "X-GitHub-Api-Version": "2022-11-28",
    ...(token ? { Authorization: `Bearer ${token}` } : {}),
  };
}

type GitHubCommit = {
  sha: string;
  html_url: string;
  author: { login: string } | null;
  commit: {
    message: string;
    committer: { date: string } | null;
    author: { name?: string; date: string } | null;
  };
};

type LatestChange = {
  sha: string;
  title: string;
  url: string;
  committedAt: string;
};

const WEB_USED_SHARED_THEME_TOKENS = new Set([
  "--theme-accent",
  "--theme-accent-hover",
  "--theme-accent-ink",
  "--theme-accent-text",
  "--theme-signal",
]);

/**
 * Strip desktop `[data-capture-theme="..."]` override blocks and desktop-only
 * `:root` tokens from `shared/themes.css` when bundling the website: the
 * website never sets `data-capture-theme` and only reads 5 shared accent/signal
 * tokens (overriding `--theme-web-*` in `apps/web/src/index.css`).
 */
function stripUnusedDesktopThemes(): Plugin {
  return {
    name: "strip-unused-desktop-themes",
    transform(code, id) {
      const cleanId = id.split("?", 1)[0];
      if (!cleanId.endsWith(".css") || !code.includes("data-capture-theme")) return null;
      const stripped = code
        .replaceAll(
          /:root\s*,\s*\[data-capture-theme=["']?mustard["']?\]\s*,\s*\[data-capture-theme=["']?custom["']?\]\s*\{([^}]*)\}/gu,
          (_match, body: string) => {
            const kept = body
              .split(";")
              .map((decl) => decl.trim())
              .filter((decl) => {
                const name = decl.split(":", 1)[0]?.trim();
                return name !== undefined && WEB_USED_SHARED_THEME_TOKENS.has(name);
              })
              .join(";");
            return `:root{${kept}}`;
          },
        )
        .replaceAll(/\[data-capture-theme=["']?[a-z-]+["']?\]\s*\{[^}]*\}/gu, "");
      return stripped === code ? null : { code: stripped, map: null };
    },
  };
}

function pullRequestNumber(title: string) {
  return (
    title.match(/\(#(\d+)\)$/u)?.[1] ?? title.match(/^Merge pull request #(\d+)/u)?.[1] ?? null
  );
}

function isDependencyUpdateCommit(entry: GitHubCommit): boolean {
  const title = entry.commit.message.split("\n", 1)[0]?.trim() ?? "";
  if (isDependencyUpdateTitle(title)) {
    return true;
  }

  const login = entry.author?.login?.toLowerCase() ?? "";
  if (login === "dependabot[bot]" || login.startsWith("dependabot")) {
    return true;
  }

  const authorName = entry.commit.author?.name?.toLowerCase() ?? "";
  return authorName === "dependabot[bot]" || authorName.startsWith("dependabot");
}

function toLatestChange(entry: GitHubCommit): LatestChange {
  const title = entry.commit.message.split("\n", 1)[0]?.trim();
  const committedAt = entry.commit.committer?.date ?? entry.commit.author?.date;

  if (!entry.sha || !entry.html_url || !title || !committedAt) {
    throw new Error("GitHub returned an incomplete commit entry");
  }

  const prNumber = pullRequestNumber(title);

  return {
    sha: entry.sha,
    title: prNumber ? title.replace(/\s+\(#\d+\)$/u, "") : title,
    url: prNumber ? `https://github.com/${REPOSITORY}/pull/${prNumber}` : entry.html_url,
    committedAt,
  };
}

async function fetchLatestChanges(): Promise<LatestChange[]> {
  const url = new URL(`https://api.github.com/repos/${REPOSITORY}/commits`);
  url.searchParams.set("sha", "main");
  url.searchParams.set("per_page", String(FETCH_COUNT));

  const response = await fetch(url, {
    headers: githubRequestHeaders(),
    // Fail the build promptly instead of hanging it on a stalled connection.
    signal: AbortSignal.timeout(30_000),
  });

  if (!response.ok) {
    throw new Error(`GitHub history request failed with ${response.status}`);
  }

  const entries = (await response.json()) as GitHubCommit[];
  if (!Array.isArray(entries) || entries.length === 0) {
    throw new Error("GitHub returned no commits for main");
  }

  const productChanges = entries
    .filter((entry) => !isDependencyUpdateCommit(entry))
    .map(toLatestChange)
    .slice(0, CHANGE_COUNT);

  if (productChanges.length === 0) {
    throw new Error("GitHub returned no product changes for main");
  }

  return productChanges;
}

export default defineConfig(async ({ command }) => {
  let latestChanges: LatestChange[];
  try {
    latestChanges = await fetchLatestChanges();
    console.log(`Fetched ${latestChanges.length} latest changes from the GitHub API.`);
  } catch (error) {
    if (command !== "serve") throw error;
    console.warn("GitHub history unavailable in dev; falling back to empty change list.", error);
    latestChanges = [];
  }

  return {
    plugins: [
      tanstackStart({
        prerender: {
          enabled: false,
        },
        server: {
          build: {
            inlineCss: true,
          },
        },
      }),
      react(),
      tailwindcss(),
      stripUnusedDesktopThemes(),
      imagetools(),
      nitro({
        compressPublicAssets: true,
        routeRules: {
          "/**": {
            headers: {
              "x-content-type-options": "nosniff",
              "referrer-policy": "strict-origin-when-cross-origin",
              "x-frame-options": "DENY",
            },
          },
          "/assets/**": {
            headers: {
              "cache-control": "public, max-age=31536000, immutable",
            },
          },
          "/fonts/**": {
            headers: {
              "cache-control": "public, max-age=31536000, immutable",
            },
          },
          "/favicon.png": {
            headers: {
              "cache-control": "public, max-age=86400",
            },
          },
          "/icon.svg": {
            headers: {
              "cache-control": "public, max-age=86400",
            },
          },
        },
      }),
    ],
    define: {
      __LATEST_CHANGES__: JSON.stringify(latestChanges),
    },
    build: {
      // Retain Vite 7's browser floor instead of adopting Vite 8's newer baseline.
      target: ["chrome107", "edge107", "firefox104", "safari16"],
    },
    server: {
      port: 5174,
      fs: {
        allow: [searchForWorkspaceRoot(import.meta.dirname)],
      },
    },
  };
});
