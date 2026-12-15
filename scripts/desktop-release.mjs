import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { isPublicPreview } from "../shared/preview-runtime.ts";

const ZERO_SHA = /^0{40}$/u;
const DESKTOP_ROOTS = [".cargo/", "apps/native/", "crates/", "shared/"];
const DESKTOP_EXACT_PATHS = new Set(["Cargo.lock", "Cargo.toml"]);
const TEST_ONLY_PATH = /(?:^|\/)[^/]+\.test\.(?:[cm]?[jt]sx?)$/u;
const NON_SHIPPING_NATIVE_PATHS = [
  /^apps\/native\/wgpu\//u,
  /^apps\/native\/wayland_drag_probe\//u,
  /^apps\/native\/macos\/Tests\//u,
  /^apps\/native\/.*\.md$/u,
  /^apps\/native\/(?:[^/]+\/)?(?:.*_(?:smoke|fixture|probe|source|receiver)|test_.*|smoke|profile)\.py$/u,
  /^apps\/native\/(?:build_.*_fixture\.sh|pipewire_.*\.(?:c|py|sh)|pipewire-fixture-sync\.patch|package\.py|thumbnail-dust\.ts)$/u,
];

/** Files whose contents can change the installed desktop app. */
export function isDesktopReleasePath(path) {
  const normalized = path.replace(/^\.\//u, "");
  if (TEST_ONLY_PATH.test(normalized) || isUnreleasedNativePath(normalized)) return false;
  return (
    DESKTOP_EXACT_PATHS.has(normalized) || DESKTOP_ROOTS.some((root) => normalized.startsWith(root))
  );
}

/** Non-shipping native harnesses, docs, probes, tests, and the retired wgpu workbench. */
export function isUnreleasedNativePath(path) {
  return NON_SHIPPING_NATIVE_PATHS.some((pattern) => pattern.test(path));
}

function dependencyNames(pkg) {
  return Object.keys({
    ...pkg?.dependencies,
    ...pkg?.devDependencies,
    ...pkg?.optionalDependencies,
    ...pkg?.peerDependencies,
  });
}

function resolvePackage(packages, from, dependency) {
  let directory = from;
  while (true) {
    const candidate = directory
      ? `${directory}/node_modules/${dependency}`
      : `node_modules/${dependency}`;
    if (packages[candidate]) return candidate;
    if (!directory) return null;
    const slash = directory.lastIndexOf("/");
    directory = slash === -1 ? "" : directory.slice(0, slash);
  }
}

const BUNDLE_WORKSPACE = "apps/native/bundle";

/**
 * The package-lock subset that can affect the desktop installers: the
 * installer bundler workspace and everything it resolves. Null when the lock
 * predates that workspace, so comparing with an older lock counts as a change.
 */
export function desktopLockSnapshot(lock) {
  const packages = lock?.packages;
  if (!packages) throw new Error("package-lock.json has no packages");
  if (!packages[BUNDLE_WORKSPACE]) return null;

  const queue = [BUNDLE_WORKSPACE];
  const visited = new Set();
  while (queue.length > 0) {
    const location = queue.shift();
    if (visited.has(location)) continue;
    visited.add(location);
    for (const dependency of dependencyNames(packages[location])) {
      const resolved = resolvePackage(packages, location, dependency);
      if (resolved && !visited.has(resolved)) queue.push(resolved);
    }
  }

  return {
    lockfileVersion: lock.lockfileVersion,
    packages: Object.fromEntries(
      [...visited].sort().map((location) => [location, packages[location]]),
    ),
  };
}

export function desktopLockChanged(before, after) {
  if (!before || !after) return true;
  return JSON.stringify(desktopLockSnapshot(before)) !== JSON.stringify(desktopLockSnapshot(after));
}

export function desktopReleaseImpact(paths, beforeLock, afterLock) {
  const direct = paths.filter(isDesktopReleasePath);
  const lockChanged =
    paths.includes("package-lock.json") && desktopLockChanged(beforeLock, afterLock);
  return {
    shouldRelease: direct.length > 0 || lockChanged,
    paths: [...direct, ...(lockChanged ? ["package-lock.json (desktop dependency graph)"] : [])],
  };
}

function git(args, options = {}) {
  return execFileSync("git", args, { encoding: "utf8", ...options }).trim();
}

function refExists(ref) {
  if (!ref || ZERO_SHA.test(ref)) return false;
  try {
    execFileSync("git", ["rev-parse", "--verify", `${ref}^{commit}`], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function fileAt(ref, path) {
  if (!refExists(ref)) return null;
  try {
    return JSON.parse(git(["show", `${ref}:${path}`]));
  } catch {
    return null;
  }
}

function changedPaths(before, after) {
  const args = refExists(before)
    ? ["diff", "--name-only", "--diff-filter=ACDMRTUXB", before, after]
    : ["ls-tree", "--name-only", "-r", after];
  const output = git(args);
  return output ? output.split(/\r?\n/u) : [];
}

export function releaseImpactBetween(before, after) {
  const paths = changedPaths(before, after);
  return desktopReleaseImpact(
    paths,
    paths.includes("package-lock.json") ? fileAt(before, "package-lock.json") : null,
    paths.includes("package-lock.json") ? fileAt(after, "package-lock.json") : null,
  );
}

function commitMessage(commit) {
  const [authorName, authorEmail, subject, ...body] = git([
    "show",
    "-s",
    "--format=%an%n%ae%n%s%n%b",
    commit,
  ]).split(/\r?\n/u);
  return { authorName, authorEmail, subject, body: body.join("\n").trim() };
}

function firstParent(commit) {
  try {
    return git(["rev-parse", `${commit}^1`]);
  } catch {
    return "";
  }
}

const PLATFORMS = ["macos", "windows", "linux"];
const PLATFORM_LABELS = { macos: "macOS", windows: "Windows", linux: "Linux" };
// Files under a native host reach only that host's app; shared code reaches all.
const HOST_PLATFORMS = {
  "apps/native/macos/": "macos",
  "apps/native/windows/": "windows",
  "apps/native/gtk/": "linux",
};

/** The platforms ("macos", "windows", "linux") whose apps the files reach. */
export function platformsFor(paths) {
  const platforms = new Set();
  for (const path of paths) {
    const host = Object.keys(HOST_PLATFORMS).find((root) => path.startsWith(root));
    if (!host) return [...PLATFORMS];
    platforms.add(HOST_PLATFORMS[host]);
  }
  return PLATFORMS.filter((platform) => platforms.has(platform));
}

/** A notes line; update_notice.rs shows a labelled line only on the platforms it names. */
export function noteLine(text, platforms) {
  if (platforms.length === PLATFORMS.length) return `* ${text}`;
  const label = PLATFORMS.filter((platform) => platforms.includes(platform))
    .map((platform) => PLATFORM_LABELS[platform])
    .join(", ");
  return `* **${label}:** ${text}`;
}

function noteForCommit(commit) {
  const { authorName, authorEmail, subject, body } = commitMessage(commit);
  if (
    /^dependabot(?:\[bot\])?$/iu.test(authorName) ||
    /(?:^|\+)dependabot(?:\[bot\])?@/iu.test(authorEmail) ||
    /^Bump\b/iu.test(subject)
  )
    return null;

  // Apps show these lines, so they carry titles only: no commit or PR links.
  const squash = /^(.*?) \(#(\d+)\)$/u.exec(subject);
  if (squash) return { key: `pr-${squash[2]}`, title: squash[1] };

  const merge = /^Merge pull request #(\d+)\b/u.exec(subject);
  if (merge) {
    const title =
      body
        .split(/\r?\n/u)
        .find((line) => line.trim())
        ?.trim() ?? subject;
    return { key: `pr-${merge[1]}`, title };
  }

  return { key: `commit-${commit}`, title: subject };
}

const SUBJECT_PLATFORMS = { macos: "macos", windows: "windows", gtk: "linux", linux: "linux" };

/**
 * A title and its platforms. A subject that opens with a platform its files
 * reach ("macOS editor: …", "GTK: …") is for that platform alone; the label
 * names it, so the title drops it.
 */
function notePlatforms(title, paths) {
  const reached = platformsFor(paths);
  const named = /^(macOS|Windows|GTK|Linux)(?::\s*|\s+)(\S.*)$/iu.exec(title);
  const platform = named && SUBJECT_PLATFORMS[named[1].toLowerCase()];
  if (!platform || !reached.includes(platform)) return { title, platforms: reached };
  return { title: named[2][0].toUpperCase() + named[2].slice(1), platforms: [platform] };
}

/** Commit-title notes for `commits`, each `{ commit, paths }`. */
export function releaseNotes(commits) {
  const notes = new Map();
  for (const { commit, paths } of commits) {
    const note = noteForCommit(commit);
    if (!note) continue;
    const seen = notes.get(note.key);
    const { title, platforms } = notePlatforms(note.title, paths);
    notes.set(note.key, {
      title: seen?.title ?? title,
      platforms: new Set([...(seen?.platforms ?? []), ...platforms]),
    });
  }
  const lines = [...notes.values()].map(({ title, platforms }) => noteLine(title, [...platforms]));
  return `## What's Changed\n${lines.join("\n") || "No user-facing desktop changes in this release."}\n`;
}

/** Nearest published public Preview on main's history, never an unmarked native or draft tag. */
export function previousPreviewTag(head, releases) {
  const validTags = new Set(
    releases
      .filter((release) => !release.draft && isPublicPreview(release))
      .map((release) => release.tag_name),
  );
  if (validTags.size === 0) return "";
  try {
    // Walk first-parent decorated commits instead of passing every historical
    // tag as `--match` arguments, which would eventually hit ARG_MAX (E2BIG).
    const output = git([
      "log",
      "--first-parent",
      "--simplify-by-decoration",
      "--decorate=full",
      "--format=%D",
      head,
    ]);
    for (const line of output.split(/\r?\n/u)) {
      if (!line.trim()) continue;
      const matches = [];
      for (const ref of line.split(", ")) {
        if (!ref.startsWith("tag: refs/tags/")) continue;
        const name = ref.slice("tag: refs/tags/".length).trim();
        if (validTags.has(name)) matches.push(name);
      }
      if (matches.length > 0) {
        matches.sort((a, b) => b.localeCompare(a, "en", { numeric: true }));
        return matches[0];
      }
    }
    return "";
  } catch {
    return "";
  }
}

export function releaseNotesBetween(before, after) {
  const range = refExists(before) ? `${before}..${after}` : after;
  const output = git(["rev-list", "--reverse", range]);
  const qualifying = (output ? output.split(/\r?\n/u) : [])
    .map((commit) => ({
      commit,
      paths: releaseImpactBetween(firstParent(commit), commit).paths.filter(
        (path) => !isUnreleasedNativePath(path),
      ),
    }))
    .filter(({ paths }) => paths.length > 0);
  return releaseNotes(qualifying);
}

function appendOutput(entries) {
  const output = process.env.GITHUB_OUTPUT;
  if (!output) return;
  appendFileSync(
    output,
    `${Object.entries(entries)
      .map(([key, value]) => `${key}=${value}`)
      .join("\n")}\n`,
  );
}

function main() {
  const [command, ...args] = process.argv.slice(2);
  if (command === "baseline") {
    const [head, releasesPath] = args;
    if (!head || !releasesPath)
      throw new Error("usage: desktop-release.mjs baseline <head> <releases.json>");
    const tag = previousPreviewTag(head, JSON.parse(readFileSync(releasesPath, "utf8")));
    appendOutput({ previous_tag: tag });
    process.stdout.write(`Previous published Preview: ${tag || "none"}.\n`);
    return;
  }
  if (command === "changed") {
    const [before, after] = args;
    if (!after) throw new Error("usage: desktop-release.mjs changed <before> <after>");
    const impact = releaseImpactBetween(before, after);
    appendOutput({ should_release: String(impact.shouldRelease) });
    process.stdout.write(`${JSON.stringify(impact)}\n`);
    return;
  }

  if (command === "notes") {
    const [after, outputPath, before] = args;
    if (!after || !outputPath || before === undefined) {
      throw new Error("usage: desktop-release.mjs notes <after> <output-path> <previous-tag>");
    }
    writeFileSync(outputPath, releaseNotesBetween(before, after));
    process.stdout.write(
      `Generated desktop release notes since ${before || "repository start"}.\n`,
    );
    return;
  }

  throw new Error("usage: desktop-release.mjs <baseline|changed|notes> ...");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main();
}
