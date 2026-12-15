import { createReadStream, createWriteStream, readFileSync, writeFileSync } from "node:fs";
import { mkdir, readdir, stat } from "node:fs/promises";
import { basename, join, resolve } from "node:path";
import { rewriteGithubApiAssetUrls } from "./release-assets.mjs";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { pathToFileURL } from "node:url";

const API_VERSION = "2022-11-28";

function configuration() {
  const repository = process.env.GITHUB_REPOSITORY;
  const token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN;
  if (!repository || !/^[^/\s]+\/[^/\s]+$/u.test(repository)) {
    throw new Error("GITHUB_REPOSITORY must identify the repository as owner/name");
  }
  if (!token) throw new Error("GH_TOKEN or GITHUB_TOKEN is required");
  return { repository, token };
}

export async function githubRequest(url, options = {}) {
  const { token } = configuration();
  const response = await fetch(url, {
    ...options,
    headers: {
      Accept: "application/vnd.github+json",
      Authorization: `Bearer ${token}`,
      "X-GitHub-Api-Version": API_VERSION,
      ...options.headers,
    },
  });
  if (!response.ok) {
    const detail = (await response.text()).trim();
    throw new Error(`GitHub request failed (${response.status}): ${detail || response.statusText}`);
  }
  return response;
}

export function apiUrl(path) {
  const { repository } = configuration();
  return `https://api.github.com/repos/${repository}/${path}`;
}

async function release(releaseId) {
  const response = await githubRequest(apiUrl(`releases/${releaseId}`));
  return response.json();
}

export async function releaseAssets(releaseId) {
  // A release with patch updates from many earlier builds has more than one
  // page of assets; the first page alone dropped the FFmpeg source archive.
  const assets = [];
  for (let page = 1; ; page += 1) {
    const batch = await (
      await githubRequest(apiUrl(`releases/${releaseId}/assets?per_page=100&page=${page}`))
    ).json();
    assets.push(...batch);
    if (batch.length < 100) return assets;
  }
}

export async function deleteAsset(assetId) {
  await githubRequest(apiUrl(`releases/assets/${assetId}`), { method: "DELETE" });
}

export async function rewriteUpdaterManifestUrls(releaseId, latestPath, tag) {
  // Draft GitHub releases report tag_name as untagged-*; callers must pass the
  // public CalVer (or channel) tag the assets will be downloaded from after publish.
  const { repository } = configuration();
  const latest = JSON.parse(readFileSync(latestPath, "utf8"));
  const rewritten = rewriteGithubApiAssetUrls(latest, await releaseAssets(releaseId), {
    repository,
    tag,
  });
  writeFileSync(latestPath, `${JSON.stringify(latest, null, 2)}\n`);
  process.stdout.write(
    rewritten === 0
      ? `Updater manifest already uses Releases download URLs.\n`
      : `Rewrote ${rewritten} updater download URL${rewritten === 1 ? "" : "s"} to GitHub Releases.\n`,
  );
}

const TRANSFER_CONCURRENCY = 4;

async function runBounded(items, concurrency, task) {
  let cursor = 0;
  const workers = Array.from({ length: Math.min(concurrency, items.length) }, async () => {
    while (cursor < items.length) {
      const index = cursor;
      cursor += 1;
      await task(items[index], index);
    }
  });
  await Promise.all(workers);
}

export async function uploadReleaseAssets(releaseId, paths) {
  if (paths.length === 0) throw new Error("at least one release asset is required");
  const currentRelease = await release(releaseId);
  const uploadUrl = currentRelease.upload_url?.replace(/\{\?.*$/u, "");
  if (!uploadUrl) throw new Error(`release ${releaseId} is missing its upload URL`);

  const existingByName = new Map();
  for (const asset of await releaseAssets(releaseId)) {
    const list = existingByName.get(asset.name) ?? [];
    list.push(asset);
    existingByName.set(asset.name, list);
  }

  for (const path of paths) {
    const name = basename(path);
    const metadata = await stat(path);
    if (!metadata.isFile()) throw new Error(`release asset is not a file: ${path}`);

    const existing = existingByName.get(name) ?? [];
    for (const asset of existing) await deleteAsset(asset.id);
    existingByName.delete(name);

    const body = createReadStream(path);
    await githubRequest(`${uploadUrl}?name=${encodeURIComponent(name)}`, {
      method: "POST",
      headers: {
        "Content-Length": String(metadata.size),
        "Content-Type": "application/octet-stream",
      },
      body,
      duplex: "half",
    });
    process.stdout.write(`Uploaded ${name} to release ${releaseId}.\n`);
  }
}

export async function downloadReleaseAssets(releaseId, directory) {
  const destination = resolve(directory);
  await mkdir(destination, { recursive: true });
  if ((await readdir(destination)).length !== 0) {
    throw new Error(`release asset directory must be empty: ${destination}`);
  }

  const assets = await releaseAssets(releaseId);
  if (assets.length === 0) throw new Error(`release ${releaseId} has no assets`);
  for (const asset of assets) {
    if (!asset.name || basename(asset.name) !== asset.name || /[/\\]/u.test(asset.name)) {
      throw new Error(`release ${releaseId} has an unsafe asset name`);
    }
  }
  await runBounded(assets, TRANSFER_CONCURRENCY, async (asset) => {
    const response = await githubRequest(apiUrl(`releases/assets/${asset.id}`), {
      headers: { Accept: "application/octet-stream" },
    });
    if (!response.body) throw new Error(`release asset ${asset.name} returned no body`);
    await pipeline(
      Readable.fromWeb(response.body),
      createWriteStream(join(destination, asset.name)),
    );
    process.stdout.write(`Downloaded ${asset.name} from release ${releaseId}.\n`);
  });
}

export async function syncReleaseAssets(releaseId, directory) {
  const source = resolve(directory);
  const entries = await readdir(source, { withFileTypes: true });
  if (entries.length === 0) {
    throw new Error(`release asset directory must not be empty: ${source}`);
  }

  const paths = entries
    .sort((left, right) => left.name.localeCompare(right.name))
    .map((entry) => {
      if (!entry.isFile() || basename(entry.name) !== entry.name || /[/\\]/u.test(entry.name)) {
        throw new Error(`release asset directory contains an unsafe entry: ${entry.name}`);
      }
      return join(source, entry.name);
    });
  const expectedNames = new Set(paths.map((path) => basename(path)));

  // Upload the complete new set before removing versioned assets from the prior
  // Preview. A failed sync therefore leaves at least one usable installer set.
  await uploadReleaseAssets(releaseId, paths);
  for (const asset of await releaseAssets(releaseId)) {
    if (!expectedNames.has(asset.name)) {
      await deleteAsset(asset.id);
      process.stdout.write(`Removed stale ${asset.name} from release ${releaseId}.\n`);
    }
  }
}

async function main(args) {
  const [command, releaseId, ...rest] = args;
  if (!/^[1-9]\d*$/u.test(releaseId ?? "")) {
    throw new Error("release ID must be a positive integer");
  }
  if (command === "upload") {
    await uploadReleaseAssets(releaseId, rest);
    return;
  }
  if (command === "download") {
    if (rest.length !== 1) {
      throw new Error("download requires exactly one destination directory");
    }
    await downloadReleaseAssets(releaseId, rest[0]);
    return;
  }
  if (command === "sync") {
    if (rest.length !== 1) {
      throw new Error("sync requires exactly one source directory");
    }
    await syncReleaseAssets(releaseId, rest[0]);
    return;
  }
  if (command === "rewrite-updater-urls") {
    if (rest.length !== 2) {
      throw new Error("rewrite-updater-urls requires a latest.json path and a public download tag");
    }
    await rewriteUpdaterManifestUrls(releaseId, rest[0], rest[1]);
    return;
  }
  throw new Error(
    "usage: node scripts/github-release-assets.mjs <upload|download|sync|rewrite-updater-urls> <release-id> <paths...>",
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main(process.argv.slice(2));
}
