/** Bytes of each asset in the `preview` release, keyed by file name. */
export type DownloadSizes = Record<string, number>;

// Sizes change only when a preview publishes, so each server asks GitHub at
// most every 10 minutes and keeps the last good answer when GitHub fails.
const SIZES_TTL_MS = 10 * 60_000;
const GITHUB_TIMEOUT_MS = 3_000;
let sizes: { at: number; value: DownloadSizes } | undefined;
let refreshing: Promise<void> | undefined;

export function parseDownloadSizes(release: unknown): DownloadSizes {
  const assets = (release as { assets?: unknown } | null)?.assets;
  if (!Array.isArray(assets)) throw new Error("Release has no assets");
  const parsed: DownloadSizes = {};
  for (const { name, size } of assets) {
    if (typeof name === "string" && Number.isSafeInteger(size) && size > 0) parsed[name] = size;
  }
  return parsed;
}

async function fetchDownloadSizes(): Promise<DownloadSizes> {
  const token = process.env.GITHUB_TOKEN?.trim();
  const response = await fetch(
    "https://api.github.com/repos/joswayski/captures/releases/tags/preview",
    {
      headers: {
        Accept: "application/vnd.github+json",
        "User-Agent": "captures-web",
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
      },
      signal: AbortSignal.timeout(GITHUB_TIMEOUT_MS),
    },
  );
  if (!response.ok) throw new Error(`Release request failed with ${response.status}`);
  return parseDownloadSizes(await response.json());
}

function refresh() {
  refreshing ??= fetchDownloadSizes()
    .then((value) => {
      sizes = { at: Date.now(), value };
    })
    .catch(() => {
      sizes = { at: Date.now(), value: sizes?.value ?? {} };
    })
    .finally(() => {
      refreshing = undefined;
    });
  return refreshing;
}

export async function getDownloadSizes(): Promise<DownloadSizes> {
  if (!sizes) await refresh();
  else if (Date.now() - sizes.at > SIZES_TTL_MS) void refresh();
  return sizes?.value ?? {};
}
