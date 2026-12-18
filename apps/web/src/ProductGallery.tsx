import { lazy, Suspense, useCallback, useId, useState, type MouseEvent } from "react";
import type { Picture } from "vite-imagetools";

// Phones get 720 or 1080 px AVIF instead of the full-size JPEG; resized JPEGs
// stay as the fallback. Widths stop at each still's own width.
import captureSelection from "../../../docs/images/capture-selection.jpg?w=720;1080;1600&format=avif;jpg&as=picture";
import collapsedMiniPreviews from "../../../docs/images/collapsed-mini-previews.jpg?format=avif;jpg&as=picture";
import preferences from "../../../docs/images/preferences.jpg?w=720;1080;1200&format=avif;jpg&as=picture";
import screenshotEditor from "../../../docs/images/screenshot-editor.jpg?w=720;1080;1440&format=avif;jpg&as=picture";
import videoEditor from "../../../docs/images/video-editor.jpg?w=720;1080;1440&format=avif;jpg&as=picture";
import { PRODUCT_SHOTS, type ProductShot } from "./productShots";

const loadProductLightbox = () => import("./ProductLightbox");
const ProductLightbox = lazy(loadProductLightbox);

const SHOT_PICTURE = {
  "capture-selection.jpg": captureSelection,
  "collapsed-mini-previews.jpg": collapsedMiniPreviews,
  "preferences.jpg": preferences,
  "screenshot-editor.jpg": screenshotEditor,
  "video-editor.jpg": videoEditor,
} as const satisfies Record<ProductShot["file"], Picture>;

/**
 * The width a still is drawn at, so the browser fetches the smallest file
 * that stays sharp. Mirrors `.product-gallery` in index.css: up to 64rem wide
 * with 1.5rem margins, stacked below 40rem, and side by side above it with a
 * 1.25rem gap, each still taking `share` of the row.
 */
function gallerySizes(share: number, columns: number) {
  const gaps = (columns - 1) * 1.25;
  const fraction = share.toFixed(3);
  return [
    `(min-width: 67rem) calc(${64 - gaps}rem * ${fraction})`,
    `(min-width: 40rem) calc((100vw - ${3 + gaps}rem) * ${fraction})`,
    "calc(100vw - 3rem)",
  ].join(", ");
}

/** The hero's AVIF candidates and `sizes`, preloaded by the homepage route. */
export const HERO_PRELOAD = {
  imageSrcSet: SHOT_PICTURE[PRODUCT_SHOTS[0].file].sources.avif,
  imageSizes: gallerySizes(1, 1),
};

const GALLERY_ROWS = (() => {
  const indexed = PRODUCT_SHOTS.map((shot, index) => ({ shot, index }));
  const [hero, ...rest] = indexed;
  const grouped = [[hero]];
  for (let i = 0; i < rest.length; i += 2) grouped.push(rest.slice(i, i + 2));

  return grouped.map((row) => {
    const rowAspect = row.reduce((sum, { shot }) => sum + shot.width / shot.height, 0);
    return {
      key: row[0].shot.id,
      items: row.map(({ shot, index }) => {
        const aspect = shot.width / shot.height;
        return {
          shot,
          index,
          aspect,
          picture: SHOT_PICTURE[shot.file],
          sizes: gallerySizes(aspect / rowAspect, row.length),
        };
      }),
    };
  });
})();

function prefetchLightbox() {
  void loadProductLightbox();
}

/**
 * Anybase-style layout: the first still spans the gallery, the rest sit in
 * pairs below it. Each pair's widths follow the shots' aspect ratios, so both
 * stills in a row share one height without cropping or letterboxing. Clicking
 * a shot opens the lightbox.
 */
export default function ProductGallery() {
  const headingId = useId();
  const [openIndex, setOpenIndex] = useState<number | null>(null);
  const [lastOpenedIndex, setLastOpenedIndex] = useState<number | null>(null);
  const [openedByPointer, setOpenedByPointer] = useState(false);

  function open(index: number, event: MouseEvent) {
    setOpenedByPointer(event.detail > 0);
    setLastOpenedIndex(index);
    setOpenIndex(index);
  }

  const handleClose = useCallback(() => setOpenIndex(null), []);

  const activeShot = lastOpenedIndex === null ? null : PRODUCT_SHOTS[openIndex ?? lastOpenedIndex];

  return (
    <section aria-labelledby={headingId} className="product-gallery mt-16">
      <h2 id={headingId} className="sr-only">
        Screenshots
      </h2>

      <div className="mt-5 flex flex-col gap-6 sm:gap-5">
        {GALLERY_ROWS.map((row) => (
          <div key={row.key} className="product-gallery-row">
            {row.items.map(({ shot, index, aspect, picture, sizes }) => (
              <figure key={shot.id} className="product-gallery-item" style={{ flexGrow: aspect }}>
                <button
                  type="button"
                  className="product-gallery-shot"
                  aria-haspopup="dialog"
                  aria-label={`Open larger view: ${shot.title}`}
                  onPointerEnter={prefetchLightbox}
                  onFocus={prefetchLightbox}
                  onClick={(event) => open(index, event)}
                >
                  <picture>
                    <source type="image/avif" srcSet={picture.sources.avif} sizes={sizes} />
                    <img
                      src={picture.img.src}
                      srcSet={picture.sources.jpeg}
                      sizes={sizes}
                      alt={shot.alt}
                      width={shot.width}
                      height={shot.height}
                      decoding="async"
                      loading={index < 1 ? "eager" : "lazy"}
                      fetchPriority={index < 1 ? "high" : undefined}
                      draggable={false}
                    />
                  </picture>
                </button>
                <figcaption className="product-gallery-caption">
                  <span className="block font-medium text-ink">{shot.title}</span>
                  {shot.description}
                </figcaption>
              </figure>
            ))}
          </div>
        ))}
      </div>

      {activeShot ? (
        <Suspense fallback={null}>
          <ProductLightbox
            open={openIndex !== null}
            picture={SHOT_PICTURE[activeShot.file]}
            shot={activeShot}
            onClose={handleClose}
            suppressFocusRing={openedByPointer}
          />
        </Suspense>
      ) : null}
    </section>
  );
}
