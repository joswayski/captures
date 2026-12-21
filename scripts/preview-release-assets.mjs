import { readFileSync, readdirSync, renameSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const REQUIRED_ASSETS = {
  macos: (name) => name.endsWith(".dmg"),
  windows: (name) => name.endsWith("-setup.exe") || name.endsWith("_setup.exe"),
  linuxDeb: (name) => name.endsWith(".deb"),
  linuxAppImage: (name) => name.endsWith(".AppImage"),
  updater: (name) => name === "latest.json",
};

/** Stable filenames on the permanent `preview` channel so README links never go stale. */
export const PREVIEW_CHANNEL_ASSET_NAMES = {
  macos: "Captures-macOS-Apple-Silicon.dmg",
  windows: "Captures-Windows-x64-setup.exe",
  linuxDeb: "Captures-Linux-x64.deb",
  linuxAppImage: "Captures-Linux-x64.AppImage",
  updater: "latest.json",
};

export function previewReleaseAssets(names) {
  const uniqueNames = [...new Set(names)].sort();
  if (uniqueNames.length !== names.length) {
    throw new Error("Preview release assets contain duplicate names");
  }

  const selected = {};
  for (const [platform, matches] of Object.entries(REQUIRED_ASSETS)) {
    const candidates = uniqueNames.filter(matches);
    if (candidates.length !== 1) {
      throw new Error(
        `Preview release requires exactly one ${platform} asset; found ${candidates.length}`,
      );
    }
    selected[platform] = candidates[0];
  }

  const expectedNames = new Set(Object.values(selected));
  const unexpected = uniqueNames.filter((name) => !expectedNames.has(name));
  if (unexpected.length > 0) {
    throw new Error(`Preview release contains unexpected assets: ${unexpected.join(", ")}`);
  }
  return selected;
}

/** Rows of the download table each release page starts with, labelled as in the README. */
const DOWNLOAD_ROWS = [
  ["macos", "macOS 13+ (Apple silicon)"],
  ["windows", "Windows 11 (x64)"],
  ["linuxDeb", "Ubuntu / Debian (x64)"],
  ["linuxAppImage", "Other Linux (x64 AppImage)"],
];

const DOWNLOAD_HEADING = "## Download";
const DOWNLOAD_FOOTER = "The other files on this page are for automatic updates.";

/** The `## Download` table linking each installer in `assets` under `baseUrl`. */
export function downloadSection(baseUrl, assets) {
  const rows = DOWNLOAD_ROWS.map(([platform, label]) => {
    const name = assets[platform];
    if (!name) throw new Error(`Download table requires a ${platform} installer`);
    return `| ${label} | [${name}](${baseUrl}/${encodeURIComponent(name)}) |`;
  });
  return [
    DOWNLOAD_HEADING,
    "",
    "| Platform | Download |",
    "| --- | --- |",
    ...rows,
    "",
    DOWNLOAD_FOOTER,
  ].join("\n");
}

/**
 * `body` without its download table, so the updater changelog built from
 * release bodies holds only the notes.
 */
export function withoutDownloadSection(body) {
  const lines = body.split("\n");
  const start = lines.findIndex((line) => line.trim() === DOWNLOAD_HEADING);
  const end = lines.findIndex((line, index) => index > start && line.trim() === DOWNLOAD_FOOTER);
  if (start === -1 || end === -1) return body;
  return [...lines.slice(0, start), ...lines.slice(end + 1)].join("\n").trim();
}

/**
 * A dated release's body with a download table for its own installers on top.
 * `tag` is passed in because a draft reports an untagged-* tag_name.
 */
export function releaseBodyWithDownloads(release, tag) {
  const names = (release.assets ?? []).map((asset) => asset.name);
  const installers = {};
  for (const [platform] of DOWNLOAD_ROWS) {
    const candidates = names.filter(REQUIRED_ASSETS[platform]);
    if (candidates.length !== 1) {
      throw new Error(
        `Release requires exactly one ${platform} installer; found ${candidates.length}`,
      );
    }
    installers[platform] = candidates[0];
  }
  const repoUrl = release.html_url.slice(0, release.html_url.indexOf("/releases/"));
  const baseUrl = `${repoUrl}/releases/download/${encodeURIComponent(tag)}`;
  const notes = withoutDownloadSection(release.body ?? "");
  return `${downloadSection(baseUrl, installers)}\n\n${notes}`.trim();
}

export function previewReleaseAssetsIn(directory) {
  const root = resolve(directory);
  const entries = readdirSync(root, { withFileTypes: true });
  for (const entry of entries) {
    if (!entry.isFile()) {
      throw new Error(`Preview release asset is not a file: ${entry.name}`);
    }
  }
  return previewReleaseAssets(entries.map((entry) => entry.name));
}

/**
 * Validate installer assets in `directory`, then rename them to the stable
 * Preview channel names used by the README and permanent `preview` release.
 * Accepts either versioned Tauri package names or names that are already stable.
 */
export function preparePreviewChannelAssets(directory) {
  const root = resolve(directory);
  const selected = previewReleaseAssetsIn(root);
  const prepared = {};

  for (const [platform, sourceName] of Object.entries(selected)) {
    const targetName = PREVIEW_CHANNEL_ASSET_NAMES[platform];
    if (!targetName) {
      throw new Error(`No stable Preview channel name for ${platform}`);
    }
    if (sourceName !== targetName) {
      renameSync(join(root, sourceName), join(root, targetName));
    }
    prepared[platform] = targetName;
  }

  return prepared;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command, ...args] = process.argv.slice(2);
  if (command === "download-section" && args.length === 2) {
    process.stdout.write(`${downloadSection(args[0], JSON.parse(args[1]))}\n`);
  } else if (command === "release-body" && args.length === 2) {
    process.stdout.write(
      `${releaseBodyWithDownloads(JSON.parse(readFileSync(args[0], "utf8")), args[1])}\n`,
    );
  } else if ((command === "select" || command === "prepare") && args.length === 1) {
    const result =
      command === "prepare"
        ? preparePreviewChannelAssets(args[0])
        : previewReleaseAssetsIn(args[0]);
    process.stdout.write(`${JSON.stringify(result)}\n`);
  } else {
    throw new Error(
      "usage: node scripts/preview-release-assets.mjs <select|prepare> <directory> | download-section <base-url> <assets-json> | release-body <release.json> <tag>",
    );
  }
}
