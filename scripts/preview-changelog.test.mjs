import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "vitest";
import { fileURLToPath } from "node:url";

import {
  MAX_MANIFEST_BYTES,
  applyPreviewChangelog,
  manifestText,
  previewChangelog,
} from "./preview-changelog.mjs";
import { encodedPreviewVersion } from "./preview-release.mjs";

function release({ tag, body, draft = false, prerelease = true, id = 1, assets = [] }) {
  return { tag_name: tag, body, draft, prerelease, id, assets };
}

test("encodes dated Preview tags as Tauri SemVer and display CalVer", () => {
  assert.deepEqual(encodedPreviewVersion("v2026.08.27.5"), {
    version: "2026.8.2705",
    displayVersion: "2026.08.27.5",
    order: [2026, 8, 27, 5],
  });
  assert.equal(encodedPreviewVersion("preview"), null);
});

test("stacks dated Preview notes newest first and ignores other releases", () => {
  const changelog = previewChangelog([
    release({ tag: "preview", body: "Channel page", id: 99 }),
    release({ tag: "v2026.08.27.4", body: "Four", id: 4 }),
    release({ tag: "v2026.08.27.5", body: "Five", id: 5 }),
    release({ tag: "v2026.08.27.3", body: "Draft three", draft: true, id: 3 }),
    release({ tag: "v1.2.3", body: "Stable", prerelease: false, id: 2 }),
    release({ tag: "v2026.08.27.2", body: "Two", id: 2 }),
  ]);

  assert.deepEqual(changelog, [
    { version: "2026.8.2705", display_version: "2026.08.27.5", notes: "Five" },
    { version: "2026.8.2704", display_version: "2026.08.27.4", notes: "Four" },
    { version: "2026.8.2702", display_version: "2026.08.27.2", notes: "Two" },
  ]);
});

test("drops the oldest changelog entries to keep latest.json under the size limit", () => {
  const body = "x".repeat(20 * 1024);
  const releases = Array.from({ length: 12 }, (_, index) =>
    release({ tag: `v2026.08.27.${index + 1}`, body: `${index + 1} ${body}` }),
  );
  const latest = { version: "2026.8.2712", notes: "Twelve", platforms: {} };
  const updated = applyPreviewChangelog(latest, releases);
  const size = Buffer.byteLength(manifestText(updated));
  assert.ok(size <= MAX_MANIFEST_BYTES, `${size} bytes`);
  // About six 20 KiB entries fit in 128 KiB; the newest ones are kept, in order.
  const kept = updated.changelog.map((entry) => entry.display_version);
  assert.ok(kept.length >= 5 && kept.length < 12, kept.join());
  assert.deepEqual(
    kept,
    Array.from({ length: kept.length }, (_, index) => `2026.08.27.${12 - index}`),
  );
});

test("rejects a manifest that is not the newest changelog version", () => {
  assert.throws(
    () =>
      applyPreviewChangelog({ version: "2026.8.2704", notes: "Four", platforms: {} }, [
        release({ tag: "v2026.08.27.5", body: "Five" }),
      ]),
    /does not match newest changelog 2026\.8\.2705/u,
  );
});

test("a new Tauri manifest excludes intervening native notes without changing its assets", () => {
  const latest = {
    version: "2026.10.1802",
    platforms: {
      "darwin-aarch64": { signature: "signed-tauri", url: "https://example.com/tauri" },
    },
  };
  const releases = [
    release({
      tag: "v2026.10.18.2",
      body: "New Tauri",
      assets: [{ name: "captures-tauri.json", state: "uploaded" }],
    }),
    release({ tag: "v2026.10.18.1", body: "New native" }),
    release({ tag: "v2026.10.11.7", body: "Native" }),
    release({ tag: "v2026.10.11.4", body: "Tauri" }),
    release({ tag: "v2026.10.11.3", body: "Earlier" }),
  ];
  const updated = applyPreviewChangelog(latest, releases, "v2026.10.18.2");
  assert.deepEqual(updated.platforms, latest.platforms);
  assert.equal(updated.version, "2026.10.1802");
  assert.deepEqual(
    updated.changelog.map((entry) => entry.notes),
    ["New Tauri", "Tauri", "Earlier"],
  );
  assert.throws(() => applyPreviewChangelog(latest, releases, "v2026.10.11.3"), /does not match/u);
  assert.throws(() => applyPreviewChangelog(latest, releases, "preview"), /invalid Preview/u);
});

test("writes changelog onto latest.json for the Preview channel", () => {
  const directory = mkdtempSync(join(tmpdir(), "captures-preview-changelog-"));
  const latestPath = join(directory, "latest.json");
  const releasesPath = join(directory, "releases.json");
  writeFileSync(
    latestPath,
    JSON.stringify({
      version: "2026.8.2705",
      notes: "Five",
      platforms: { "darwin-aarch64": { url: "https://example.com", signature: "sig" } },
    }),
  );
  writeFileSync(
    releasesPath,
    JSON.stringify([
      release({ tag: "v2026.08.27.4", body: "Four" }),
      release({
        tag: "v2026.08.27.5",
        body: "## Download\n\n| Platform | Download |\n| --- | --- |\n| macOS | [a.dmg](u) |\n\nThe other files on this page are for automatic updates.\n\nFive",
      }),
    ]),
  );

  const result = spawnSync(
    process.execPath,
    [
      fileURLToPath(new URL("./preview-changelog.mjs", import.meta.url)),
      "apply",
      latestPath,
      releasesPath,
    ],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 0, result.stderr);

  const updated = JSON.parse(readFileSync(latestPath, "utf8"));
  assert.equal(updated.version, "2026.8.2705");
  assert.equal(updated.notes, "Five");
  assert.deepEqual(updated.changelog, [
    { version: "2026.8.2705", display_version: "2026.08.27.5", notes: "Five" },
    { version: "2026.8.2704", display_version: "2026.08.27.4", notes: "Four" },
  ]);
});
