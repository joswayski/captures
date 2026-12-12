import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "vitest";
import { fileURLToPath } from "node:url";

import { PRODUCT_SHOTS } from "./productShots.ts";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "../../..");
const imagesDir = join(repoRoot, "docs/images");

test("website product shots cover the README stills with unique files", () => {
  assert.deepEqual(
    PRODUCT_SHOTS.map((shot) => shot.id),
    [
      "capture-selection",
      "screenshot-editor",
      "collapsed-mini-previews",
      "video-editor",
      "preferences",
    ],
  );
  const readme = readFileSync(join(repoRoot, "README.md"), "utf8");
  const readmeFiles = [...readme.matchAll(/docs\/images\/([a-z0-9-]+\.jpg)/gu)].map(
    (match) => match[1],
  );
  assert.deepEqual(
    readmeFiles,
    PRODUCT_SHOTS.map((shot) => shot.file),
  );
  assert.equal(PRODUCT_SHOTS.length, 5);
  const files = new Set(PRODUCT_SHOTS.map((shot) => shot.file));
  const ids = new Set(PRODUCT_SHOTS.map((shot) => shot.id));
  assert.equal(files.size, PRODUCT_SHOTS.length);
  assert.equal(ids.size, PRODUCT_SHOTS.length);
  for (const shot of PRODUCT_SHOTS) {
    assert.match(shot.file, /^[a-z0-9-]+\.jpg$/u);
    assert.ok(shot.title.trim());
    assert.ok(shot.description.trim());
    assert.ok(shot.alt.length > 20);
    assert.ok(shot.width > 0);
    assert.ok(shot.height > 0);
  }
});

test("each product shot file exists and matches the declared JPEG size", () => {
  for (const shot of PRODUCT_SHOTS) {
    const path = join(imagesDir, shot.file);
    const bytes = readFileSync(path);
    const size = jpegSize(bytes);
    assert.deepEqual(size, { width: shot.width, height: shot.height }, `${shot.file} dimensions`);
  }
});

test("each product shot has a same-size AVIF the website serves first", () => {
  for (const shot of PRODUCT_SHOTS) {
    const file = shot.file.replace(/\.jpg$/u, ".avif");
    const bytes = readFileSync(join(imagesDir, file));
    assert.equal(bytes.toString("latin1", 4, 12), "ftypavif", `${file} is not an AVIF`);
    // The image spatial extents ('ispe') box: version/flags, then width and height.
    const ispe = bytes.indexOf("ispe", 0, "latin1");
    assert.ok(ispe > 0, `${file} is missing its ispe box`);
    assert.deepEqual(
      { width: bytes.readUInt32BE(ispe + 8), height: bytes.readUInt32BE(ispe + 12) },
      { width: shot.width, height: shot.height },
      `${file} dimensions`,
    );
    assert.ok(bytes.length < readFileSync(join(imagesDir, shot.file)).length, `${file} size`);
  }
});

function jpegSize(bytes: Buffer) {
  if (bytes[0] !== 0xff || bytes[1] !== 0xd8) {
    throw new Error("Not a JPEG");
  }

  let offset = 2;
  while (offset + 8 < bytes.length) {
    if (bytes[offset] !== 0xff) {
      throw new Error("Invalid JPEG marker");
    }
    const marker = bytes[offset + 1];
    if (marker === 0xd8 || marker === 0xd9 || (marker >= 0xd0 && marker <= 0xd7)) {
      offset += 2;
      continue;
    }
    const length = (bytes[offset + 2] << 8) | bytes[offset + 3];
    if (isStartOfFrame(marker)) {
      return {
        height: (bytes[offset + 5] << 8) | bytes[offset + 6],
        width: (bytes[offset + 7] << 8) | bytes[offset + 8],
      };
    }
    offset += 2 + length;
  }

  throw new Error("JPEG is missing a start-of-frame marker");
}

function isStartOfFrame(marker: number) {
  return (
    (marker >= 0xc0 && marker <= 0xc3) ||
    (marker >= 0xc5 && marker <= 0xc7) ||
    (marker >= 0xc9 && marker <= 0xcb) ||
    (marker >= 0xcd && marker <= 0xcf)
  );
}
