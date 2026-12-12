/// <reference types="vite/client" />

declare module "*&as=picture" {
  const picture: import("vite-imagetools").Picture;
  export default picture;
}

type LatestChange = {
  /** Full commit SHA (used to match Preview release status). */
  sha: string;
  title: string;
  url: string;
  committedAt: string;
  pullRequest: number | null;
};

declare const __LATEST_CHANGES__: readonly LatestChange[];
