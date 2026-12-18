import { createFileRoute } from "@tanstack/react-router";
import { createServerFn } from "@tanstack/react-start";
import { getRequestHeader, setResponseHeader } from "@tanstack/react-start/server";
import { detectPreviewDownloadIdFromRequest } from "../detectPreviewDownload";
import Home from "../pages/Home";
import { HERO_PRELOAD } from "../ProductGallery";

const HOMEPAGE_HINT_HEADERS = "User-Agent, Sec-CH-UA-Platform, Sec-CH-UA-Mobile";

let cookingPreviewModule: Promise<typeof import("../server/cookingPreview")> | null = null;

function loadCookingPreviewModule() {
  cookingPreviewModule ??= import("../server/cookingPreview");
  return cookingPreviewModule;
}

const getHomepageData = createServerFn({ method: "GET" }).handler(async () => {
  setResponseHeader("Vary", HOMEPAGE_HINT_HEADERS);
  setResponseHeader("Accept-CH", "Sec-CH-UA-Platform, Sec-CH-UA-Mobile");
  setResponseHeader("Cache-Control", "private");
  const previewDownloadId = detectPreviewDownloadIdFromRequest({
    userAgent: getRequestHeader("user-agent") ?? "",
    secChUaPlatform: getRequestHeader("sec-ch-ua-platform"),
    secChUaMobile: getRequestHeader("sec-ch-ua-mobile"),
  });
  let cookingShas: string[];
  try {
    const { resolveCookingPreviewShas } = await loadCookingPreviewModule();
    cookingShas = await resolveCookingPreviewShas(__LATEST_CHANGES__);
  } catch {
    cookingShas = [];
  }
  return { previewDownloadId, cookingShas };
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
    const { previewDownloadId, cookingShas } = await getHomepageData();
    return {
      initialNow: Date.now(),
      previewDownloadId,
      cookingShas,
    };
  },
  staleTime: Number.POSITIVE_INFINITY,
  component: HomeRoute,
});

function HomeRoute() {
  return <Home {...Route.useLoaderData()} latestChanges={__LATEST_CHANGES__} />;
}
