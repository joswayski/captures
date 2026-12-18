import {
  COOKING_MAX_AGE_MS,
  COOKING_STATUS_CACHE_MS,
  cookingPreviewShas,
  type CookingChange,
  type GitHubWorkflowRun,
} from "../cookingPreview.ts";
import { isPublicPreview } from "../../../../shared/preview-runtime.ts";

const REPO_API = "https://api.github.com/repos/joswayski/captures";
const PREVIEW_TAG = /^v(\d{4})\.(\d{2})\.(\d{2})\.([1-9]\d?)$/u;
const GITHUB_TIMEOUT_MS = 5_000;
/** Cap how long cold homepage SSR waits on GitHub before returning [] while warming the cache. */
const COLD_SSR_WAIT_MS = 1_000;
/** How long to serve the fallback before retrying GitHub after a failed lookup. */
const FAILURE_RETRY_MS = 60_000;
/** Minimum backoff when GitHub rate-limits the server without an explicit reset header. */
const RATE_LIMIT_RETRY_MS = 10 * 60_000;
const MAX_RETRY_BACKOFF_MS = COOKING_STATUS_CACHE_MS;

class GitHubRequestError extends Error {
  readonly status: number;
  readonly retryAfterMs: number | null;

  constructor(status: number, retryAfterMs: number | null) {
    super(`GitHub request failed (${status})`);
    this.name = "GitHubRequestError";
    this.status = status;
    this.retryAfterMs = retryAfterMs;
  }
}

function retryAfterMsFromResponse(response: Response, now: number): number | null {
  const retryAfter = response.headers.get("retry-after");
  if (retryAfter) {
    const seconds = Number(retryAfter);
    if (Number.isFinite(seconds) && seconds > 0) {
      return Math.min(Math.max(seconds * 1_000, FAILURE_RETRY_MS), MAX_RETRY_BACKOFF_MS);
    }
    const timestamp = Date.parse(retryAfter);
    if (Number.isFinite(timestamp) && timestamp > now) {
      return Math.min(Math.max(timestamp - now, FAILURE_RETRY_MS), MAX_RETRY_BACKOFF_MS);
    }
  }

  const rateLimitReset = response.headers.get("x-ratelimit-reset");
  const rateLimitRemaining = response.headers.get("x-ratelimit-remaining");
  if (
    rateLimitReset &&
    (response.status === 429 || response.status === 403 || rateLimitRemaining === "0")
  ) {
    const resetSeconds = Number(rateLimitReset);
    if (Number.isFinite(resetSeconds) && resetSeconds * 1_000 > now) {
      return Math.min(Math.max(resetSeconds * 1_000 - now, FAILURE_RETRY_MS), MAX_RETRY_BACKOFF_MS);
    }
  }

  if (response.status === 429 || response.status === 403) {
    return RATE_LIMIT_RETRY_MS;
  }

  return null;
}

type GitHubRelease = {
  draft: boolean;
  tag_name: string;
  target_commitish: string;
  assets?: { name: string; state?: string }[];
};

type GitHubWorkflowRuns = {
  workflow_runs?: GitHubWorkflowRun[];
};

type CookingPreviewCache = {
  key: string;
  expiresAt: number;
  value: readonly string[];
};

let cookingPreviewCache: CookingPreviewCache | null = null;
let cookingPreviewInflight: {
  key: string;
  promise: Promise<string[]>;
  coldWaitElapsed: boolean;
} | null = null;
const changeListKeys = new WeakMap<readonly CookingChange[], string>();
const changeListNewestCommitMs = new WeakMap<readonly CookingChange[], number>();

function changesCacheKey(changes: readonly CookingChange[]): string {
  const existing = changeListKeys.get(changes);
  if (existing !== undefined) return existing;
  const key = changes.map((change) => change.sha).join(",");
  changeListKeys.set(changes, key);
  return key;
}

function hasAnyChangeWithinCookingWindow(changes: readonly CookingChange[], now: number): boolean {
  let newestMs = changeListNewestCommitMs.get(changes);
  if (newestMs === undefined) {
    newestMs = Number.NEGATIVE_INFINITY;
    for (const change of changes) {
      const parsed = Date.parse(change.committedAt);
      if (Number.isFinite(parsed) && parsed > newestMs) {
        newestMs = parsed;
      }
    }
    changeListNewestCommitMs.set(changes, newestMs);
  }
  return Number.isFinite(newestMs) && now - newestMs <= COOKING_MAX_AGE_MS;
}

function previewVersion(tag: string) {
  const match = PREVIEW_TAG.exec(tag);
  if (!match) return null;
  return match.slice(1).map(Number);
}

function comparePreviewVersions(left: number[], right: number[]) {
  for (let index = 0; index < left.length; index += 1) {
    const order = left[index] - right[index];
    if (order !== 0) return order;
  }
  return 0;
}

const githubEtagCache = new Map<string, { etag: string; data: unknown }>();
const MAX_GITHUB_ETAG_ENTRIES = 16;

async function githubJson<TRaw, TCached = TRaw>(
  path: string,
  project?: (raw: TRaw) => TCached,
): Promise<TCached> {
  const token = process.env.GITHUB_TOKEN?.trim();
  const cached = githubEtagCache.get(path);
  const response = await fetch(`${REPO_API}${path}`, {
    headers: {
      Accept: "application/vnd.github+json",
      "User-Agent": "captures-web",
      "X-GitHub-Api-Version": "2022-11-28",
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
      ...(cached ? { "If-None-Match": cached.etag } : {}),
    },
    // Homepage SSR awaits these lookups; a hung GitHub connection must not
    // stall page responses indefinitely.
    signal: AbortSignal.timeout(GITHUB_TIMEOUT_MS),
  });
  if (response.status === 304 && cached) {
    return cached.data as TCached;
  }
  if (!response.ok) {
    throw new GitHubRequestError(response.status, retryAfterMsFromResponse(response, Date.now()));
  }
  const raw = (await response.json()) as TRaw;
  const data = project ? project(raw) : (raw as unknown as TCached);
  const etag = response.headers.get("etag");
  if (etag) {
    if (githubEtagCache.size >= MAX_GITHUB_ETAG_ENTRIES && !githubEtagCache.has(path)) {
      const oldest = githubEtagCache.keys().next().value;
      if (oldest !== undefined) githubEtagCache.delete(oldest);
    }
    githubEtagCache.set(path, { etag, data });
  }
  return data;
}

function projectReleases(releases: GitHubRelease[]): GitHubRelease[] {
  return releases.map((release) => ({
    draft: release.draft,
    tag_name: release.tag_name,
    target_commitish: release.target_commitish,
    assets: release.assets?.map((asset) => ({ name: asset.name, state: asset.state })),
  }));
}

function projectWorkflowRuns(payload: GitHubWorkflowRuns): GitHubWorkflowRun[] {
  return (payload.workflow_runs ?? []).map((run) => ({
    head_sha: run.head_sha,
    status: run.status,
    conclusion: run.conclusion,
  }));
}

function selectBestPreviewRelease(releases: readonly GitHubRelease[]) {
  let best: { version: number[]; tag: string; commitish: string } | null = null;
  for (const release of releases) {
    if (release.draft || !isPublicPreview(release)) continue;
    const version = previewVersion(release.tag_name);
    if (!version) continue;
    if (!best || comparePreviewVersions(version, best.version) > 0) {
      best = {
        version,
        tag: release.tag_name,
        commitish: release.target_commitish,
      };
    }
  }
  return best;
}

async function latestPublishedPreviewCommit(): Promise<string | null> {
  // Fetch the newest 10 releases first (~4x smaller JSON than 40); only fall
  // back to 40 if a full page of 10 contained no public preview release.
  const recentReleases = await githubJson<GitHubRelease[], GitHubRelease[]>(
    "/releases?per_page=10",
    projectReleases,
  );
  let best = selectBestPreviewRelease(recentReleases);
  if (!best && recentReleases.length >= 10) {
    const moreReleases = await githubJson<GitHubRelease[], GitHubRelease[]>(
      "/releases?per_page=40",
      projectReleases,
    );
    best = selectBestPreviewRelease(moreReleases);
  }

  if (!best) return null;
  // Releases usually pin the full SHA; fall back if CI used a branch name.
  if (/^[0-9a-f]{40}$/iu.test(best.commitish)) return best.commitish.toLowerCase();

  try {
    const ref = await githubJson<{ object: { sha: string; type: string } }>(
      `/git/ref/tags/${encodeURIComponent(best.tag)}`,
    );
    if (ref.object.type === "commit") return ref.object.sha.toLowerCase();
    const tagObject = await githubJson<{ object: { sha: string } }>(`/git/tags/${ref.object.sha}`);
    return tagObject.object.sha.toLowerCase();
  } catch {
    return null;
  }
}

async function recentReleaseRuns(): Promise<GitHubWorkflowRun[]> {
  try {
    return await githubJson<GitHubWorkflowRuns, GitHubWorkflowRun[]>(
      "/actions/workflows/release.yml/runs?per_page=30",
      projectWorkflowRuns,
    );
  } catch {
    // Actions API can be picky unauthenticated; releases alone still cover lagging publishes.
    return [];
  }
}

async function loadCookingPreviewShas(changes: readonly CookingChange[]): Promise<string[]> {
  const now = Date.now();
  const [publishedCommit, runs] = await Promise.all([
    latestPublishedPreviewCommit(),
    recentReleaseRuns(),
  ]);
  return cookingPreviewShas(changes, { publishedCommit, runs, now });
}

/** Resolve cooking SHAs, reusing the last GitHub lookup for an hour. */
export async function resolveCookingPreviewShas(
  changes: readonly CookingChange[],
): Promise<string[]> {
  if (changes.length === 0) return [];

  const now = Date.now();
  // Commits older than COOKING_MAX_AGE_MS can never cook, so skip GitHub
  // requests and cold-start SSR waits completely once the window has passed.
  if (!hasAnyChangeWithinCookingWindow(changes, now)) {
    return [];
  }

  const cacheKey = changesCacheKey(changes);
  const cached = cookingPreviewCache?.key === cacheKey ? cookingPreviewCache : null;
  if (cached && now < cached.expiresAt) {
    return [...cached.value];
  }

  let inflightEntry = cookingPreviewInflight?.key === cacheKey ? cookingPreviewInflight : null;
  if (!inflightEntry) {
    const promise = loadCookingPreviewShas(changes)
      .then((value) => {
        cookingPreviewCache = {
          key: cacheKey,
          expiresAt: Date.now() + COOKING_STATUS_CACHE_MS,
          value,
        };
        return value;
      })
      .catch((error: unknown) => {
        // Back off instead of retrying GitHub on every request during an
        // outage or rate limit. Serve the last known value (possibly expired) meanwhile.
        const fallback = cookingPreviewCache?.key === cacheKey ? cookingPreviewCache.value : [];
        const retryDelayMs =
          error instanceof GitHubRequestError && error.retryAfterMs !== null
            ? error.retryAfterMs
            : FAILURE_RETRY_MS;
        cookingPreviewCache = {
          key: cacheKey,
          expiresAt: Date.now() + retryDelayMs,
          value: fallback,
        };
        console.error("cooking preview lookup failed", error);
        return [...fallback];
      })
      .finally(() => {
        if (cookingPreviewInflight?.promise === promise) {
          cookingPreviewInflight = null;
        }
      });

    inflightEntry = { key: cacheKey, promise, coldWaitElapsed: false };
    cookingPreviewInflight = inflightEntry;
  }

  if (cached) {
    // Serve the last known status immediately while refreshing in the background.
    return [...cached.value];
  }

  if (inflightEntry.coldWaitElapsed) {
    // An earlier cold-start request already timed out waiting on this inflight
    // GitHub lookup; return immediately instead of stalling every visitor.
    return [];
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  const entry = inflightEntry;
  const timeout = new Promise<string[]>((resolve) => {
    timer = setTimeout(() => {
      entry.coldWaitElapsed = true;
      resolve([]);
    }, COLD_SSR_WAIT_MS);
  });
  try {
    return await Promise.race([entry.promise, timeout]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}
