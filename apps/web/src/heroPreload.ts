import captureSelection from "../../../docs/images/capture-selection.jpg?w=720;1080;1600&format=avif;jpg&as=picture";

/**
 * The width a still is drawn at, so the browser fetches the smallest file
 * that stays sharp. Mirrors `.product-gallery` in index.css: up to 64rem wide
 * with 1.5rem margins, stacked below 40rem, and side by side above it with a
 * 1.25rem gap, each still taking `share` of the row.
 */
export function gallerySizes(share: number, columns: number) {
  const gaps = (columns - 1) * 1.25;
  const fraction = share.toFixed(3);
  return [
    `(min-width: 67rem) calc(${64 - gaps}rem * ${fraction})`,
    `(min-width: 40rem) calc((100vw - ${3 + gaps}rem) * ${fraction})`,
    "calc(100vw - 3rem)",
  ].join(", ");
}

export { captureSelection };

/** The hero's AVIF candidates and `sizes`, preloaded by the homepage route. */
export const HERO_PRELOAD = {
  imageSrcSet: captureSelection.sources.avif,
  imageSizes: gallerySizes(1, 1),
};
