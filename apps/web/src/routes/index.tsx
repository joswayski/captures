import { createFileRoute } from "@tanstack/react-router";
import { createServerFn } from "@tanstack/react-start";
import { getRequestHeader, setResponseHeader } from "@tanstack/react-start/server";
import { detectPreviewDownloadIdFromRequest } from "../detectPreviewDownload";
import Home from "../pages/Home";
import { HERO_PRELOAD } from "../ProductGallery";

const HOMEPAGE_HINT_HEADERS = "User-Agent, Sec-CH-UA-Platform, Sec-CH-UA-Mobile";

const getPreviewDownloadId = createServerFn({ method: "GET" }).handler(() => {
  setResponseHeader("Vary", HOMEPAGE_HINT_HEADERS);
  setResponseHeader("Accept-CH", "Sec-CH-UA-Platform, Sec-CH-UA-Mobile");
  setResponseHeader("Cache-Control", "private");
  return detectPreviewDownloadIdFromRequest({
    userAgent: getRequestHeader("user-agent") ?? "",
    secChUaPlatform: getRequestHeader("sec-ch-ua-platform"),
    secChUaMobile: getRequestHeader("sec-ch-ua-mobile"),
  });
});

const getCookingPreviewShas = createServerFn({ method: "GET" }).handler(async () => {
  try {
    const { resolveCookingPreviewShas } = await import("../server/cookingPreview");
    return await resolveCookingPreviewShas(__LATEST_CHANGES__);
  } catch {
    return [];
  }
});

export const Route = createFileRoute("/")({
  // React does not preload an <img> inside <picture>, so preload the hero's
  // AVIF here, with the gallery's sizes so it picks the same file; browsers
  // without AVIF skip this and load the JPEG.
  head: () => ({
    links: [
      { rel: "preload", as: "image", type: "image/avif", fetchPriority: "high", ...HERO_PRELOAD },
    ],
  }),
  loader: async () => {
    const [previewDownloadId, cookingShas] = await Promise.all([
      getPreviewDownloadId(),
      getCookingPreviewShas(),
    ]);
    return {
      initialNow: Date.now(),
      latestChanges: __LATEST_CHANGES__,
      previewDownloadId,
      cookingShas,
    };
  },
  staleTime: Number.POSITIVE_INFINITY,
  component: HomeRoute,
});

function HomeRoute() {
  return <Home {...Route.useLoaderData()} />;
}
