import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import type { Picture } from "vite-imagetools";

import "./ProductLightbox.css";
import type { ProductShot } from "./productShots";
import {
  FIT_TRANSFORM,
  MAX_SCALE,
  ZOOM_BUTTON_FACTOR,
  clampPan,
  clearRestoredDialogFocus,
  isZoomed,
  pointerDistance,
  pointerMidpoint,
  scaleAroundPoint,
  shouldCloseOnSwipe,
  toggleZoom,
  wheelScaleFactor,
  zoomFromCenter,
  type Point,
  type Size,
  type ZoomTransform,
} from "./productLightboxModel";

type ProductLightboxProps = {
  open: boolean;
  picture: Picture;
  shot: ProductShot;
  onClose: () => void;
  suppressFocusRing?: boolean;
};

function firstTwoPoints(pointers: Map<number, Point>): [Point | undefined, Point | undefined] {
  const iter = pointers.values();
  return [iter.next().value, iter.next().value];
}

export default function ProductLightbox({
  open,
  picture,
  shot,
  onClose,
  suppressFocusRing = false,
}: ProductLightboxProps) {
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const viewportRef = useRef<HTMLDivElement>(null);
  const imageRef = useRef<HTMLImageElement>(null);
  const zoomRef = useRef<ZoomTransform>(FIT_TRANSFORM);
  const fittedRef = useRef<Size>({ width: 0, height: 0 });
  const viewportSizeRef = useRef<Size>({ width: 0, height: 0 });
  const viewportRectRef = useRef<{ left: number; top: number } | null>(null);
  const pointersRef = useRef<Map<number, Point> | null>(null);
  const pinchRef = useRef<{ distance: number; transform: ZoomTransform } | null>(null);
  const panRef = useRef<{ x: number; y: number; transform: ZoomTransform } | null>(null);
  const gestureStartRef = useRef<{ x: number; y: number; onImage: boolean } | null>(null);
  const movedRef = useRef(false);
  const rafRef = useRef(0);
  const pendingAnimateRef = useRef(false);
  const [zoomed, setZoomed] = useState(false);
  const [atMaxZoom, setAtMaxZoom] = useState(false);

  function getPointers() {
    pointersRef.current ??= new Map<number, Point>();
    return pointersRef.current;
  }

  const applyTransformToDom = useCallback((transform: ZoomTransform, animate: boolean) => {
    const image = imageRef.current;
    if (!image) return;
    image.classList.toggle("is-settling", animate);
    image.style.transform = `translate(${transform.x}px, ${transform.y}px) scale(${transform.scale})`;
  }, []);

  const syncZoomControls = useCallback((scale: number) => {
    const nextZoomed = isZoomed(scale);
    const nextAtMax = scale >= MAX_SCALE - 0.01;
    setZoomed((prev) => (prev === nextZoomed ? prev : nextZoomed));
    setAtMaxZoom((prev) => (prev === nextAtMax ? prev : nextAtMax));
  }, []);

  const commit = useCallback(
    (next: ZoomTransform, animate: boolean) => {
      const clamped = clampPan(next, viewportSizeRef.current, fittedRef.current);
      zoomRef.current = clamped;
      syncZoomControls(clamped.scale);
      if (animate) {
        if (rafRef.current) {
          cancelAnimationFrame(rafRef.current);
          rafRef.current = 0;
        }
        applyTransformToDom(clamped, true);
        return;
      }
      pendingAnimateRef.current = false;
      if (rafRef.current === 0) {
        rafRef.current = requestAnimationFrame(() => {
          rafRef.current = 0;
          applyTransformToDom(zoomRef.current, pendingAnimateRef.current);
        });
      }
    },
    [applyTransformToDom, syncZoomControls],
  );

  const zoomBy = useCallback(
    (factor: number) => {
      commit(
        zoomFromCenter(
          zoomRef.current,
          zoomRef.current.scale * factor,
          viewportSizeRef.current,
          fittedRef.current,
        ),
        true,
      );
    },
    [commit],
  );

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    let frame1 = 0;
    let frame2 = 0;
    if (rafRef.current) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = 0;
    }
    pointersRef.current?.clear();
    pinchRef.current = null;
    panRef.current = null;
    gestureStartRef.current = null;
    movedRef.current = false;
    viewportRectRef.current = null;
    if (open) {
      if (!dialog.open) dialog.showModal();
      zoomRef.current = FIT_TRANSFORM;
      applyTransformToDom(FIT_TRANSFORM, false);
      syncZoomControls(FIT_TRANSFORM.scale);
    } else if (dialog.open) {
      dialog.close();
      // Closing a modal restores focus as if it were keyboard navigation, which
      // leaves a blue :focus-visible ring on the gallery after a tap.
      clearRestoredDialogFocus(suppressFocusRing);
      frame1 = requestAnimationFrame(() => {
        frame2 = requestAnimationFrame(() => clearRestoredDialogFocus(suppressFocusRing));
      });
    }
    return () => {
      if (frame1) cancelAnimationFrame(frame1);
      if (frame2) cancelAnimationFrame(frame2);
      if (rafRef.current) {
        cancelAnimationFrame(rafRef.current);
        rafRef.current = 0;
      }
    };
  }, [open, suppressFocusRing, applyTransformToDom, syncZoomControls]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    function handleClose() {
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  useEffect(() => {
    if (!open) return;
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = "hidden";
    return () => {
      document.body.style.overflow = previousOverflow;
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const image = imageRef.current;
    const viewport = viewportRef.current;
    if (image === null || viewport === null) return;
    const imageEl = image;
    const viewportEl = viewport;

    function updateSize() {
      fittedRef.current = { width: imageEl.offsetWidth, height: imageEl.offsetHeight };
      viewportSizeRef.current = { width: viewportEl.clientWidth, height: viewportEl.clientHeight };
      const rect = viewportEl.getBoundingClientRect();
      viewportRectRef.current = { left: rect.left, top: rect.top };
      const current = zoomRef.current;
      const clamped = clampPan(current, viewportSizeRef.current, fittedRef.current);
      if (clamped.scale === current.scale && clamped.x === current.x && clamped.y === current.y) {
        return;
      }
      zoomRef.current = clamped;
      applyTransformToDom(clamped, false);
      syncZoomControls(clamped.scale);
    }

    const observer = new ResizeObserver(updateSize);
    observer.observe(imageEl);
    observer.observe(viewportEl);
    imageEl.addEventListener("load", updateSize);
    updateSize();
    return () => {
      observer.disconnect();
      imageEl.removeEventListener("load", updateSize);
    };
  }, [open, picture, applyTransformToDom, syncZoomControls]);

  useEffect(() => {
    if (!open) return;
    const viewport = viewportRef.current;
    if (viewport === null) return;
    const viewportEl = viewport;

    function onWheel(event: WheelEvent) {
      event.preventDefault();
      let rect = viewportRectRef.current;
      if (!rect) {
        const measured = viewportEl.getBoundingClientRect();
        rect = { left: measured.left, top: measured.top };
        viewportRectRef.current = rect;
      }
      commit(
        scaleAroundPoint(
          zoomRef.current,
          zoomRef.current.scale * wheelScaleFactor(event.deltaY),
          { x: event.clientX - rect.left, y: event.clientY - rect.top },
          viewportSizeRef.current,
          fittedRef.current,
        ),
        false,
      );
    }

    viewportEl.addEventListener("wheel", onWheel, { passive: false });
    return () => viewportEl.removeEventListener("wheel", onWheel);
  }, [open, picture, commit]);

  useEffect(() => {
    if (!open) return;
    function onKeyDown(event: KeyboardEvent) {
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === "+" || event.key === "=") {
        event.preventDefault();
        zoomBy(ZOOM_BUTTON_FACTOR);
      } else if (event.key === "-" || event.key === "_") {
        event.preventDefault();
        zoomBy(1 / ZOOM_BUTTON_FACTOR);
      } else if (event.key === "0") {
        event.preventDefault();
        commit(FIT_TRANSFORM, true);
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, picture, commit, zoomBy]);

  function handlePointerDown(event: ReactPointerEvent<HTMLDivElement>) {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
    } catch {
      // Synthetic or unsupported pointer events may reject capture.
    }
    if (viewportRef.current) {
      const measured = viewportRef.current.getBoundingClientRect();
      viewportRectRef.current = { left: measured.left, top: measured.top };
    }
    const pointers = getPointers();
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    const onImage = event.target === imageRef.current;
    if (pointers.size === 1) {
      movedRef.current = false;
      gestureStartRef.current = { x: event.clientX, y: event.clientY, onImage };
    }
    if (pointers.size === 2) {
      movedRef.current = true;
      panRef.current = null;
      const [first, second] = firstTwoPoints(pointers);
      if (first && second) {
        pinchRef.current = {
          distance: Math.max(1, pointerDistance(first, second)),
          transform: zoomRef.current,
        };
      }
      return;
    }
    if (isZoomed(zoomRef.current.scale)) {
      panRef.current = { x: event.clientX, y: event.clientY, transform: zoomRef.current };
    }
  }

  function handlePointerMove(event: ReactPointerEvent<HTMLDivElement>) {
    const pointers = pointersRef.current;
    const previous = pointers?.get(event.pointerId);
    if (!pointers || !previous) return;
    const start = gestureStartRef.current;
    if (
      !movedRef.current &&
      ((start && Math.hypot(event.clientX - start.x, event.clientY - start.y) > 6) ||
        Math.hypot(event.clientX - previous.x, event.clientY - previous.y) > 6)
    ) {
      movedRef.current = true;
    }
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });

    if (pointers.size >= 2 && pinchRef.current && viewportRef.current) {
      const [first, second] = firstTwoPoints(pointers);
      if (!first || !second) return;
      const distance = Math.max(1, pointerDistance(first, second));
      const mid = pointerMidpoint(first, second);
      let rect = viewportRectRef.current;
      if (!rect) {
        const measured = viewportRef.current.getBoundingClientRect();
        rect = { left: measured.left, top: measured.top };
        viewportRectRef.current = rect;
      }
      commit(
        scaleAroundPoint(
          pinchRef.current.transform,
          pinchRef.current.transform.scale * (distance / pinchRef.current.distance),
          { x: mid.x - rect.left, y: mid.y - rect.top },
          viewportSizeRef.current,
          fittedRef.current,
        ),
        false,
      );
      return;
    }

    if (panRef.current && isZoomed(zoomRef.current.scale)) {
      commit(
        {
          scale: panRef.current.transform.scale,
          x: panRef.current.transform.x + event.clientX - panRef.current.x,
          y: panRef.current.transform.y + event.clientY - panRef.current.y,
        },
        false,
      );
    }
  }

  function handlePointerUp(event: ReactPointerEvent<HTMLDivElement>) {
    const pointers = pointersRef.current;
    if (!pointers || !pointers.delete(event.pointerId)) return;
    if (pointers.size < 2) pinchRef.current = null;
    if (pointers.size > 0) return;

    const start = gestureStartRef.current;
    const moved = movedRef.current;
    const onImage = start?.onImage ?? event.target === imageRef.current;
    gestureStartRef.current = null;
    panRef.current = null;
    movedRef.current = false;

    if (!start) return;
    const deltaX = event.clientX - start.x;
    const deltaY = event.clientY - start.y;
    if (shouldCloseOnSwipe(deltaX, deltaY, zoomRef.current.scale)) {
      onClose();
      return;
    }
    if (moved) return;
    if (!onImage) {
      if (!isZoomed(zoomRef.current.scale)) onClose();
      return;
    }

    commit(
      toggleZoom(
        zoomRef.current,
        viewportPoint(event.clientX, event.clientY),
        viewportSizeRef.current,
        fittedRef.current,
      ),
      true,
    );
  }

  function handlePointerCancel(event: ReactPointerEvent<HTMLDivElement>) {
    const pointers = pointersRef.current;
    if (!pointers || !pointers.delete(event.pointerId)) return;
    if (pointers.size < 2) pinchRef.current = null;
    if (pointers.size === 0) {
      panRef.current = null;
      gestureStartRef.current = null;
      movedRef.current = false;
    }
  }

  function viewportPoint(clientX: number, clientY: number): Point {
    const rect = viewportRectRef.current ?? viewportRef.current?.getBoundingClientRect();
    if (!rect) return { x: clientX, y: clientY };
    return { x: clientX - rect.left, y: clientY - rect.top };
  }

  const atMinZoom = !zoomed;

  return (
    <dialog ref={dialogRef} className="product-lightbox" aria-labelledby={titleId}>
      <h2 id={titleId} className="sr-only">
        {shot.title}
      </h2>
      <div className="product-lightbox-toolbar">
        <div className="product-lightbox-zoom-cluster">
          <button
            type="button"
            className="product-lightbox-tool"
            aria-label="Zoom out"
            disabled={atMinZoom}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => zoomBy(1 / ZOOM_BUTTON_FACTOR)}
          >
            <MinusIcon />
          </button>
          <button
            type="button"
            className="product-lightbox-tool"
            aria-label="Zoom in"
            disabled={atMaxZoom}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => zoomBy(ZOOM_BUTTON_FACTOR)}
          >
            <PlusIcon />
          </button>
        </div>
        <button
          type="button"
          className="product-lightbox-tool"
          onPointerDown={(event) => event.stopPropagation()}
          onClick={onClose}
        >
          <CloseIcon />
          <span className="sr-only">Close</span>
        </button>
      </div>
      <div
        ref={viewportRef}
        className={zoomed ? "product-lightbox-viewport is-zoomed" : "product-lightbox-viewport"}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerCancel}
        onLostPointerCapture={handlePointerCancel}
      >
        {/* Full size for zooming, fetched only once the dialog shows. */}
        <picture>
          <source type="image/avif" srcSet={picture.sources.avif} sizes={`${shot.width}px`} />
          <img
            ref={imageRef}
            className="product-lightbox-image"
            src={picture.img.src}
            srcSet={picture.sources.jpeg}
            sizes={`${shot.width}px`}
            alt={shot.alt}
            width={shot.width}
            height={shot.height}
            decoding="async"
            loading="eager"
            fetchPriority="high"
            draggable={false}
          />
        </picture>
      </div>
      <p className="product-lightbox-hint">
        {shot.title}
        <span aria-hidden="true"> · </span>
        {zoomed ? "Drag to pan" : "Click image or + to zoom"}
      </p>
    </dialog>
  );
}

function CloseIcon() {
  return (
    <svg
      viewBox="0 0 16 16"
      width="14"
      height="14"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M4 4l8 8M12 4l-8 8" />
    </svg>
  );
}

function PlusIcon() {
  return (
    <svg
      viewBox="0 0 16 16"
      width="14"
      height="14"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M8 3.5v9M3.5 8h9" />
    </svg>
  );
}

function MinusIcon() {
  return (
    <svg
      viewBox="0 0 16 16"
      width="14"
      height="14"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M3.5 8h9" />
    </svg>
  );
}
