import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "vitest";
import { fileURLToPath } from "node:url";

import {
  desktopLockChanged,
  desktopLockSnapshot,
  desktopReleaseImpact,
  isDesktopReleasePath,
  previousPreviewTag,
  releaseImpactBetween,
  releaseNotesBetween,
} from "./desktop-release.mjs";

function lock({ desktopVersion = "1.0.0", webVersion = "1.0.0", sharedVersion = "1.0.0" } = {}) {
  return {
    lockfileVersion: 3,
    packages: {
      "apps/native/bundle": {
        dependencies: { desktop: "*", shared: "*" },
        devDependencies: { builder: "*" },
      },
      "apps/web": { dependencies: { web: "*", shared: "*" } },
      "node_modules/desktop": { version: desktopVersion },
      "node_modules/web": { version: webVersion },
      "node_modules/shared": { version: sharedVersion },
      "node_modules/builder": { version: "1.0.0", dependencies: { shared: "*" } },
    },
  };
}

test("classifies installed-app paths without treating website, API, docs, or tests as releases", () => {
  for (const path of [
    "apps/native/bundle/tauri.conf.json",
    "crates/captures-video/src/lib.rs",
    "shared/design.css",
    ".cargo/config.toml",
    "Cargo.toml",
    "Cargo.lock",
    "apps/native/macos/Sources/CapturesNative/Main.swift",
    "apps/native/windows/src/main.rs",
    "apps/native/gtk/src/main.rs",
  ]) {
    assert.equal(isDesktopReleasePath(path), true, path);
  }

  for (const path of [
    "apps/native/wgpu/src/main.rs",
    "apps/native/wgpu/Cargo.lock",
    "apps/native/README.md",
    "apps/native/TESTING.md",
    "apps/native/gtk/README.md",
    "apps/native/gtk/smoke.py",
    "apps/native/x11_editor_smoke.py",
    "apps/native/test_smoke.py",
    "apps/native/history_fixture.py",
    "apps/native/profile.py",
    "apps/native/wayland_drag_probe/src/main.rs",
    "apps/native/macos/Tests/CapturesNativeTests/MainTests.swift",
    "scripts/native-preview-build.mjs",
    "apps/web/src/pages/Home.tsx",
    "apps/web/src/server/api.ts",
    "scripts/native-tokens.test.mjs",
    "README.md",
    "docs/images/preferences.jpg",
    ".github/workflows/release.yml",
    "scripts/release-version.mjs",
  ]) {
    assert.equal(isDesktopReleasePath(path), false, path);
  }
});

test("tracks only the package-lock dependency graph reachable from the bundler workspace", () => {
  assert.deepEqual(Object.keys(desktopLockSnapshot(lock()).packages), [
    "apps/native/bundle",
    "node_modules/builder",
    "node_modules/desktop",
    "node_modules/shared",
  ]);
  assert.equal(desktopLockChanged(lock(), lock({ webVersion: "2.0.0" })), false);
  assert.equal(desktopLockChanged(lock(), lock({ desktopVersion: "2.0.0" })), true);
  assert.equal(desktopLockChanged(lock(), lock({ sharedVersion: "2.0.0" })), true);
  const legacy = { lockfileVersion: 3, packages: { "apps/web": {} } };
  assert.equal(desktopLockChanged(legacy, lock()), true);
});

test("ignores API-only lock changes but releases desktop and shared changes", () => {
  assert.deepEqual(
    desktopReleaseImpact(
      ["apps/web/src/server/api.ts", "apps/web/package.json", "package-lock.json"],
      lock(),
      lock({ webVersion: "2.0.0" }),
    ),
    { shouldRelease: false, paths: [] },
  );
  assert.equal(desktopReleaseImpact(["shared/themes.ts"], null, null).shouldRelease, true);
  assert.equal(
    desktopReleaseImpact(
      ["apps/native/bundle/package.json", "package-lock.json"],
      lock(),
      lock({ desktopVersion: "2.0.0" }),
    ).shouldRelease,
    true,
  );
});

test("release notes omit skipped website commits from the next desktop update", () => {
  const directory = mkdtempSync(join(tmpdir(), "captures-desktop-release-notes-"));
  const originalDirectory = process.cwd();
  const runGit = (...args) =>
    execFileSync("git", args, { cwd: directory, encoding: "utf8" }).trim();
  runGit("init");
  runGit("config", "user.name", "Captures Test");
  runGit("config", "user.email", "captures@example.com");
  writeFileSync(join(directory, "README.md"), "Captures\n");
  runGit("add", "README.md");
  runGit("commit", "-m", "Initial repository");
  const base = runGit("rev-parse", "HEAD");

  mkdirSync(join(directory, "apps/web/src"), { recursive: true });
  writeFileSync(join(directory, "apps/web/src/api.ts"), "export const api = true;\n");
  runGit("add", "apps/web/src/api.ts");
  runGit("commit", "-m", "Update the hosted API (#10)");
  const webHead = runGit("rev-parse", "HEAD");

  mkdirSync(join(directory, "apps/native/gtk/src"), { recursive: true });
  writeFileSync(join(directory, "apps/native/gtk/src/app.rs"), "export const App = true;\n");
  runGit("add", "apps/native/gtk/src/app.rs");
  runGit("commit", "-m", "Fix desktop capture (#11)");

  writeFileSync(join(directory, "apps/native/gtk/src/app.rs"), "export const App = 'updated';\n");
  runGit("add", "apps/native/gtk/src/app.rs");
  runGit(
    "commit",
    "--author",
    "dependabot[bot] <49699333+dependabot[bot]@users.noreply.github.com>",
    "-m",
    "Bump vitest from 4.1.10 to 4.1.11 (#12)",
  );
  const dependencyHead = runGit("rev-parse", "HEAD");

  try {
    process.chdir(directory);
    const fallback = releaseNotesBetween(base, webHead);
    assert.equal(fallback, "## What's Changed\nNo user-facing desktop changes in this release.\n");

    const notes = releaseNotesBetween(base, dependencyHead);
    assert.doesNotMatch(notes, /hosted API/u);
    // Apps show these lines: Linux-only files get a Linux label and no links.
    assert.equal(notes, "## What's Changed\n* **Linux:** Fix desktop capture\n");

    rmSync(join(directory, "apps/native/gtk/src/app.rs"));
    runGit("add", "apps/native/gtk/src/app.rs");
    runGit("commit", "-m", "Remove obsolete desktop code (#13)");
    const deletedHead = runGit("rev-parse", "HEAD");
    assert.deepEqual(releaseImpactBetween(dependencyHead, deletedHead), {
      shouldRelease: true,
      paths: ["apps/native/gtk/src/app.rs"],
    });

    // Shared code reaches every app, but a subject that names one platform
    // keeps the line to it; a subject naming an unreached platform does not.
    mkdirSync(join(directory, "crates/core/src"), { recursive: true });
    writeFileSync(join(directory, "crates/core/src/lib.rs"), "pub fn zoom() {}\n");
    runGit("add", "crates/core/src/lib.rs");
    runGit("commit", "-m", "macOS editor: zoom the preview");
    writeFileSync(join(directory, "apps/native/gtk/src/app.rs"), "export const App = 'back';\n");
    runGit("add", "apps/native/gtk/src/app.rs");
    runGit("commit", "-m", "Windows: fix a typo in the Linux app");
    assert.equal(
      releaseNotesBetween(deletedHead, runGit("rev-parse", "HEAD")),
      "## What's Changed\n* **macOS:** Editor: zoom the preview\n* **Linux:** Windows: fix a typo in the Linux app\n",
    );
  } finally {
    process.chdir(originalDirectory);
  }
});

test("the Preview workflow gates builds and generates scoped notes", () => {
  const workflow = readFileSync(
    fileURLToPath(new URL("../.github/workflows/release.yml", import.meta.url)),
    "utf8",
  );
  assert.match(workflow, /on:\n  push:\n    branches: \[main\]\n  workflow_dispatch:/u);
  assert.match(workflow, /should_release: \$\{\{ steps\.scope\.outputs\.should_release \}\}/u);
  assert.match(workflow, /if: needs\.queue\.outputs\.should_release == 'true'/u);
  assert.match(workflow, /desktop-release\.mjs changed/u);
  assert.match(workflow, /desktop-release\.mjs"? notes/u);
  assert.match(
    workflow,
    /name: Load the current desktop release helper[\s\S]*?ref: \$\{\{ github\.sha \}\}[\s\S]*?sparse-checkout: \|\n\s+scripts\/desktop-release\.mjs\n\s+scripts\/ai-release-notes\.mjs/u,
  );
  assert.doesNotMatch(workflow, /generate_release_notes=true/u);
  assert.match(
    workflow,
    /concurrency:\n  group: captures-preview-main\n  cancel-in-progress: false\n\n/u,
  );
  assert.doesNotMatch(workflow, /wait-preview-queue|github\.event\.before/u);
  assert.match(workflow, /TRIGGER_SHA: \$\{\{ github\.sha \}\}/u);
  assert.match(workflow, /BEFORE_SHA: \$\{\{ steps\.baseline\.outputs\.previous_tag \}\}/u);
  assert.match(workflow, /"\$generated_notes" \\\n\s+"\$PREVIOUS_TAG"/u);
});

test("queued releases stay on their triggering commit while explicit historical rebuilds remain possible", () => {
  const workflow = readFileSync(
    fileURLToPath(new URL("../.github/workflows/release.yml", import.meta.url)),
    "utf8",
  );
  const script = workflow
    .match(
      /- name: Resolve the main commit to release[\s\S]*?run: \|\n([\s\S]*?)\n      - name:/u,
    )[1]
    .replace(/^          /gmu, "");
  const directory = mkdtempSync(join(tmpdir(), "captures-preview-target-"));
  const runGit = (...args) =>
    execFileSync("git", args, {
      cwd: directory,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  try {
    runGit("init", "-b", "main");
    runGit("config", "user.name", "Captures Test");
    runGit("config", "user.email", "captures@example.com");
    const commit = (message) => {
      runGit("commit", "--allow-empty", "-m", message);
      return runGit("rev-parse", "HEAD");
    };
    const historical = commit("Previous release");
    const trigger = commit("Queued release");
    const newer = commit("Main moved after the request");
    runGit("remote", "add", "origin", directory);
    const output = join(directory, "output");
    const resolve = (requested = "") => {
      writeFileSync(output, "");
      execFileSync("bash", ["-c", script], {
        cwd: directory,
        env: {
          ...process.env,
          REQUESTED_SHA: requested,
          TRIGGER_SHA: trigger,
          GITHUB_OUTPUT: output,
        },
        stdio: ["ignore", "pipe", "pipe"],
      });
      return readFileSync(output, "utf8");
    };
    assert.match(resolve(), new RegExp(`^release_sha=${trigger}\\n`, "u"));
    assert.equal(runGit("rev-parse", "origin/main"), newer);
    assert.match(resolve(historical), new RegExp(`^release_sha=${historical}\\n`, "u"));
    runGit("checkout", "-b", "unmerged", historical);
    const unmerged = commit("Not approved on main");
    assert.throws(() => resolve(unmerged), /not a commit on main/u);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("batches unpublished desktop changes, fixes, and notes across docs-only pushes", () => {
  const directory = mkdtempSync(join(tmpdir(), "captures-preview-batch-"));
  const originalDirectory = process.cwd();
  const runGit = (...args) =>
    execFileSync("git", args, {
      cwd: directory,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  const commit = (path, text) => {
    writeFileSync(join(directory, path), text);
    runGit("add", path);
    runGit("commit", "-m", text);
    return runGit("rev-parse", "HEAD");
  };
  const published = (tag_name) => ({
    tag_name,
    draft: false,
    prerelease: true,
    assets: [{ name: "captures-tauri.json", state: "uploaded" }],
  });
  try {
    runGit("init");
    runGit("config", "user.name", "Captures Test");
    runGit("config", "user.email", "captures@example.com");
    mkdirSync(join(directory, "apps/native"), { recursive: true });
    const first = commit("apps/native/app.txt", "Change 1 (#1)");
    runGit("tag", "v2026.09.05.1");
    const releases = [published("v2026.09.05.1")];
    commit("apps/native/app.txt", "Change 2 (#2)");
    runGit("tag", "v2026.09.05.2");
    releases.push({ ...published("v2026.09.05.2"), draft: true });
    commit("apps/native/app.txt", "Fix 3 (#3)");
    runGit("tag", "v2026.09.05.3"); // Orphan tag from an interrupted stage.
    runGit("tag", "v2026.10.18.1"); // Published native release must not consume Tauri changes.
    releases.push({ ...published("v2026.10.18.1"), assets: [] });
    const batch = commit("README.md", "Docs 4 (#4)");
    process.chdir(directory);
    assert.equal(previousPreviewTag(batch, releases), "v2026.09.05.1");
    assert.equal(releaseImpactBetween(first, batch).shouldRelease, true);
    assert.equal(
      releaseImpactBetween("", batch).shouldRelease,
      true,
      "bootstrap includes older desktop files",
    );
    const notes = releaseNotesBetween(previousPreviewTag(batch, releases), batch);
    assert.match(notes, /^\* Change 2$/mu);
    assert.match(notes, /Fix 3/u);
    assert.doesNotMatch(notes, /Change 1|Docs 4/u);

    // A new push cannot alter the pinned batch. After publication it belongs
    // exclusively to the next batch, and repeated/docs-only runs are skipped.
    const next = commit("apps/native/app.txt", "Change 5 (#5)");
    runGit("tag", "v2026.10.18.2", batch);
    releases.push(published("v2026.10.18.2"));
    assert.equal(previousPreviewTag(batch, releases), "v2026.10.18.2");
    assert.equal(releaseImpactBetween("v2026.10.18.2", batch).shouldRelease, false);
    const nextNotes = releaseNotesBetween(previousPreviewTag(next, releases), next);
    assert.match(nextNotes, /Change 5/u);
    assert.doesNotMatch(nextNotes, /Change 2|Fix 3/u);
    // Historical builds must not use a later published version as their base.
    assert.equal(previousPreviewTag(first, releases), "v2026.09.05.1");
    assert.equal(previousPreviewTag(next, []), "");
    runGit("tag", "v2026.09.05.5", next);
    releases.push(published("v2026.09.05.5"));
    const docs = commit("README.md", "Docs only (#6)");
    assert.equal(
      releaseImpactBetween(previousPreviewTag(docs, releases), docs).shouldRelease,
      false,
    );
  } finally {
    process.chdir(originalDirectory);
    rmSync(directory, { recursive: true, force: true });
  }
});
