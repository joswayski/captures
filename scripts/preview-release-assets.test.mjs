import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "vitest";

import {
  PREVIEW_CHANNEL_ASSET_NAMES,
  preparePreviewChannelAssets,
  previewReleaseAssets,
  releaseBodyWithDownloads,
  withoutDownloadSection,
} from "./preview-release-assets.mjs";

const completeAssets = [
  "Captures_2026.7.3103_aarch64.dmg",
  "Captures_2026.7.3103_x64-setup.exe",
  "Captures_2026.7.3103_amd64.deb",
  "Captures_2026.7.3103_amd64.AppImage",
  "latest.json",
];

const stableAssets = Object.values(PREVIEW_CHANNEL_ASSET_NAMES);

function writeAssetDir(names) {
  const directory = mkdtempSync(join(tmpdir(), "captures-preview-assets-"));
  for (const name of names) {
    writeFileSync(join(directory, name), name);
  }
  return directory;
}

test("selects one human installer for each supported Preview platform", () => {
  assert.deepEqual(previewReleaseAssets(completeAssets), {
    macos: "Captures_2026.7.3103_aarch64.dmg",
    windows: "Captures_2026.7.3103_x64-setup.exe",
    linuxDeb: "Captures_2026.7.3103_amd64.deb",
    linuxAppImage: "Captures_2026.7.3103_amd64.AppImage",
    updater: "latest.json",
  });
});

test("selects stable Preview channel names when already renamed", () => {
  assert.deepEqual(previewReleaseAssets(stableAssets), {
    ...PREVIEW_CHANNEL_ASSET_NAMES,
  });
});

test("rejects incomplete, ambiguous, or technical-only Preview assets", () => {
  assert.throws(
    () => previewReleaseAssets(completeAssets.filter((name) => !name.endsWith(".dmg"))),
    /exactly one macos asset; found 0/u,
  );
  assert.throws(
    () => previewReleaseAssets([...completeAssets, "Captures_other_aarch64.dmg"]),
    /exactly one macos asset; found 2/u,
  );
  assert.throws(
    () => previewReleaseAssets([...completeAssets, "SHA256SUMS"]),
    /unexpected assets: SHA256SUMS/u,
  );
});

test("prepares a Preview channel directory with stable asset names", () => {
  const directory = writeAssetDir(completeAssets);
  const prepared = preparePreviewChannelAssets(directory);

  assert.deepEqual(prepared, { ...PREVIEW_CHANNEL_ASSET_NAMES });
  assert.deepEqual(readdirSync(directory).sort(), stableAssets.slice().sort());
});

test("prepare is a no-op when assets already use stable names", () => {
  const directory = writeAssetDir(stableAssets);
  const prepared = preparePreviewChannelAssets(directory);

  assert.deepEqual(prepared, { ...PREVIEW_CHANNEL_ASSET_NAMES });
  assert.deepEqual(readdirSync(directory).sort(), stableAssets.slice().sort());
});

test("prepare rejects non-file entries", () => {
  const directory = writeAssetDir(completeAssets.slice(0, 4));
  mkdirSync(join(directory, "nested"));
  assert.throws(() => preparePreviewChannelAssets(directory), /not a file/u);
});

test("starts a dated release page with a table of its own installers only", () => {
  const notes = "## What's Changed\n* **Windows:** Smooth exit — It crumbles in place.";
  const names = [
    "Captures-2026.12.2009-aarch64-apple-darwin.app.tar.gz",
    "Captures-2026.12.2009-aarch64-apple-darwin.app.tar.gz.sig",
    "Captures-2026.12.2009-x86_64-pc-windows-msvc-setup.exe",
    "Captures-2026.12.2009-x86_64-pc-windows-msvc-setup.exe.mldsa65.sig",
    "Captures-2026.12.2009-x86_64-unknown-linux-gnu.AppImage",
    "Captures-2026.12.2009-x86_64-unknown-linux-gnu.AppImage.sig",
    "Captures-2026.12.2009-x86_64-unknown-linux-gnu.deb",
    "Captures-2026.12.2009-x86_64-unknown-linux-gnu.deb.sig",
    "Captures-2026.12.2009-x86_64-unknown-linux-gnu.deb.from-2026.12.2001.capturespatch",
    "Captures_2026.12.2009_aarch64.dmg",
    "latest.json",
    "SHA256SUMS",
  ];
  // A draft reports an untagged-* tag; downloads must use the real tag.
  const release = {
    tag_name: "untagged-7d6ab194",
    html_url: "https://github.com/joswayski/captures/releases/tag/untagged-7d6ab194",
    assets: names.map((name) => ({ name })),
    body: notes,
  };
  const base = "https://github.com/joswayski/captures/releases/download/v2026.12.20.9";
  const body = releaseBodyWithDownloads(release, "v2026.12.20.9");
  assert.equal(
    body,
    [
      "## Download",
      "",
      "| Platform | Download |",
      "| --- | --- |",
      `| macOS 13+ (Apple silicon) | [Captures_2026.12.2009_aarch64.dmg](${base}/Captures_2026.12.2009_aarch64.dmg) |`,
      `| Windows 11 (x64) | [Captures-2026.12.2009-x86_64-pc-windows-msvc-setup.exe](${base}/Captures-2026.12.2009-x86_64-pc-windows-msvc-setup.exe) |`,
      `| Ubuntu / Debian (x64) | [Captures-2026.12.2009-x86_64-unknown-linux-gnu.deb](${base}/Captures-2026.12.2009-x86_64-unknown-linux-gnu.deb) |`,
      `| Other Linux (x64 AppImage) | [Captures-2026.12.2009-x86_64-unknown-linux-gnu.AppImage](${base}/Captures-2026.12.2009-x86_64-unknown-linux-gnu.AppImage) |`,
      "",
      "The other files on this page are for automatic updates.",
      "",
      notes,
    ].join("\n"),
  );
  // Publishing again replaces the table instead of stacking a second one.
  assert.equal(releaseBodyWithDownloads({ ...release, body }, "v2026.12.20.9"), body);
  assert.equal(withoutDownloadSection(body), notes);
});
