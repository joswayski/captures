import { useCallback, useId, useState, type MouseEvent } from "react";

import captureSelectionAvif from "../../../docs/images/capture-selection.avif";
import captureSelection from "../../../docs/images/capture-selection.jpg";
import collapsedMiniPreviewsAvif from "../../../docs/images/collapsed-mini-previews.avif";
import collapsedMiniPreviews from "../../../docs/images/collapsed-mini-previews.jpg";
import preferencesAvif from "../../../docs/images/preferences.avif";
import preferences from "../../../docs/images/preferences.jpg";
import screenshotEditorAvif from "../../../docs/images/screenshot-editor.avif";
import screenshotEditor from "../../../docs/images/screenshot-editor.jpg";
import videoEditorAvif from "../../../docs/images/video-editor.avif";
import videoEditor from "../../../docs/images/video-editor.jpg";
import ProductLightbox from "./ProductLightbox";
import { PRODUCT_SHOTS, type ProductShot, type ShotSources } from "./productShots";

// Browsers with AVIF take the sibling `.avif` (about 60% fewer bytes than the
// JPEG); the rest, and the README, keep the JPEG.
const SHOT_SRC = {
  "capture-selection.jpg": { avif: captureSelectionAvif, jpg: captureSelection },
  "collapsed-mini-previews.jpg": { avif: collapsedMiniPreviewsAvif, jpg: collapsedMiniPreviews },
  "preferences.jpg": { avif: preferencesAvif, jpg: preferences },
  "screenshot-editor.jpg": { avif: screenshotEditorAvif, jpg: screenshotEditor },
  "video-editor.jpg": { avif: videoEditorAvif, jpg: videoEditor },
} as const satisfies Record<ProductShot["file"], ShotSources>;

/** The hero still's AVIF, preloaded by the homepage route. */
export const HERO_AVIF = SHOT_SRC[PRODUCT_SHOTS[0].file].avif;

/**
 * Anybase-style layout: the first still spans the gallery, the rest sit in
 * pairs below it. Each pair's widths follow the shots' aspect ratios, so both
 * stills in a row share one height without cropping or letterboxing. Clicking
 * a shot opens the lightbox.
 */
export default function ProductGallery() {
  const headingId = useId();
  const [openIndex, setOpenIndex] = useState<number | null>(null);
  const [openedByPointer, setOpenedByPointer] = useState(false);

  function open(index: number, event: MouseEvent) {
    setOpenedByPointer(event.detail > 0);
    setOpenIndex(index);
  }

  const handleClose = useCallback(() => setOpenIndex(null), []);

  const openShot = openIndex === null ? PRODUCT_SHOTS[0] : PRODUCT_SHOTS[openIndex];
  const [hero, ...rest] = PRODUCT_SHOTS.map((shot, index) => ({ shot, index }));
  const rows = [[hero]];
  for (let i = 0; i < rest.length; i += 2) rows.push(rest.slice(i, i + 2));

  return (
    <section aria-labelledby={headingId} className="product-gallery mt-16">
      <h2 id={headingId} className="sr-only">
        Screenshots
      </h2>

      <div className="mt-5 flex flex-col gap-6 sm:gap-5">
        {rows.map((row) => (
          <div key={row[0].shot.id} className="product-gallery-row">
            {row.map(({ shot, index }) => (
              <figure
                key={shot.id}
                className="product-gallery-item"
                style={{ flexGrow: shot.width / shot.height }}
              >
                <button
                  type="button"
                  className="product-gallery-shot"
                  aria-haspopup="dialog"
                  aria-label={`Open larger view: ${shot.title}`}
                  onClick={(event) => open(index, event)}
                >
                  <picture>
                    <source type="image/avif" srcSet={SHOT_SRC[shot.file].avif} />
                    <img
                      src={SHOT_SRC[shot.file].jpg}
                      alt={shot.alt}
                      width={shot.width}
                      height={shot.height}
                      decoding="async"
                      loading={index < 1 ? "eager" : "lazy"}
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

      <ProductLightbox
        open={openIndex !== null}
        sources={SHOT_SRC[openShot.file]}
        shot={openShot}
        onClose={handleClose}
        suppressFocusRing={openedByPointer}
      />
    </section>
  );
}
