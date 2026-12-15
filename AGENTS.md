# Repository guidance

## Product

- Captures is a work-in-progress, cross-platform screen capture utility. Keep public wording broad enough to cover screenshots, GIFs, and video.
- Clearly separate current features from roadmap ideas. Do not present tentative work as shipped or promise release dates unless the repository already commits to them.
- Since November 2026 the dated native releases are simply Captures, the live public app, not a Preview or beta. Do not call them Preview, experimental or pre-release in UI, docs, release pages or the website. The GitHub tag `preview` and other `preview` identifiers stay only because installed apps fetch `releases/download/preview/latest.json`.
- Native (AppKit, Win32, GTK4) is the public app since November 2026, approved by the maintainer after over-the-air updates (including Tauri to native) passed on macOS and Windows: `release.yml` builds and promotes validated native releases on main pushes. Public release selection requires a runtime marker (`captures-native.json`, or `captures-tauri.json` and legacy Tauri history); never infer the runtime from tooling, and unmarked October 2026 native archives stay excluded. Keep the behavior and visuals the Tauri app established, without adding unrequested controls such as Share; implement every desktop fix or feature in the native hosts (AppKit, Win32, GTK4), and fix native regressions forward. The Tauri app's source was removed in November 2026: comments citing `apps/desktop/...` refer to Git history (`git log --diff-filter=D -- apps/desktop`). Keep the updater signing key, the `linux-x86_64-deb` manifest entry and Tauri profile import, which installed Tauri apps still rely on to reach native.

## Repository map

- `apps/native` contains the native desktop hosts (`macos`, `windows`, `gtk`, and the maintenance-only `wgpu` workbench); `apps/native/bundle` holds the installer inputs (icons, plists, notices, bundler config), packaged by `scripts/native-preview-build.mjs`, which uses the Tauri CLI only as an installer bundler.
- `apps/web` contains the TanStack website and a Node server for its same-origin `/api/*` routes. AWS k3s runs that process; Cloudflare proxies `captur.es` and caches hashed static assets.
- `crates` contains the shared Rust capture and platform-integration crates.
- `DEVELOPMENT.md` contains local setup, validation, and packaging instructions.
- `docs/releases.md` contains maintainer release and recovery procedures.
- `apps/web/vite.config.ts` fetches homepage history from the GitHub API at build time and excludes Dependabot commits from Latest changes. Do not check in hardcoded or generated commit history.

## Working conventions

- Keep changes focused on the request and preserve existing behavior unless a change is intentional.
- Do not overwrite, stage, or publish unrelated work already present in the checkout.
- Assume other agents may be working in this repository concurrently. Do new work in a dedicated Git worktree, and never stash, switch, or overwrite another agent's checkout.
- Reuse established patterns in the repository before introducing a new abstraction or dependency.
- Treat macOS, Windows, and Linux parity as the default. Prefer shared UI and logic that works on every supported platform; when a fix or feature must be platform-specific, implement or stub the equivalent path on the others (or explicitly gate with `cfg` / runtime checks), and document any unavoidable limitation in the commit message and README if user-facing. Do not assume “works on my Mac” is enough—call out what was and was not verified on other platforms.
- Native hosts are AppKit (macOS), Win32 + DirectComposition/Direct2D/DirectWrite/UI Automation (Windows, Rust `windows` crate, `apps/native/windows`) and GTK4 (Linux, `apps/native/gtk`), each with Captures' token-drawn controls rather than stock widgets. The egui/wgpu workbench gets only fixes that keep CI green; no new UI polish.
- Deliver the native rewrite in cross-platform feature slices, not a complete macOS app followed by ports. Follow `docs/native-rewrite.md`; record macOS, Windows, X11, and Wayland implementation/verification status in each slice's commit messages. Stubs and unverified hosts do not complete a parity gate.
- Keep this file concise and update it when a recurring repository convention or correction should persist across future work.
- Use the AWS CLI for AWS work, never the AWS MCP server: it doesn't work in Amp. Orbs have no AWS credentials, so run the CLI from an Amp thread on one of the owner's runners, which have it configured: the Mac (`Joses-MacBook-Pro-2.local`) or the Windows PC (`desktop`). Start that thread with `create_thread` and `executor: runner`.

## Visual design

- The desktop UI is built on tokens. `shared/design.css` holds the neutral ramp, semantic surfaces, spacing, radii, elevation, and motion; `shared/themes.css` holds accent and signal palettes. Style against those tokens instead of literal colors or pixel values.
- Regular windows follow the light/dark/system appearance setting. Surfaces that float over the user's desktop (capture overlay, capture menu, recording controls, mini previews, saved/hidden recording notices, the post-update / launch tooltip) always use the fixed `--glass-*` media palette so they stay legible on any wallpaper. The update notice is a solid `--surface-raised` card in a transparent native window. The launch notice is a dark glass pill with a CSS triangle caret pointing at the tray or menu bar icon — not a rotated square. Without reliable icon geometry, use a compact, left-aligned rounded rectangle without a caret; do not stretch it to fill the native window.
- Reserve the accent for the primary capture action, selection, and focus. Keep status colors stable: signal for recording and destructive, green for saved, blue for progress.
- Review UI changes by rendering the affected native surfaces with each host's offscreen render or smoke tooling (see `apps/native/*/README.md`) and inspecting the images before claiming a surface looks right.
- Native product controls should use `captures_app::icons` shipping SVG paths on every OS (AppKit through `ShippingIcons`), not OS-specific symbols or separately drawn approximations.
- Build from neutral foundations: off-white or white and charcoal or near-black surfaces, high-contrast typography, subtle borders, and restrained shadows and corner radii.
- Do not force one accent color across the product. Use a small multi-accent palette selectively and consistently for actions, selection and focus, status, diagrams, and occasional feature moments while keeping most interface chrome neutral.
- Establish hierarchy with typography, spacing, and modular layout before color. Prefer generous whitespace, clear grids or cards, and concise copy. Keep default page and application chrome neutral; reserve gradients or large color fields for contained feature moments.
- Product imagery and illustrations may carry more color than their surrounding interface. Preserve accessible contrast and give recurring accent colors stable meanings.

## Documentation

- Every change must leave the root `README.md` accurate. Update it when a change affects features, platform support, shortcuts, setup, build commands, privacy, networking, releases, or deployment.
- Keep the root README product-focused. Put local setup, validation, and packaging details in `DEVELOPMENT.md`.
- If a change does not need a README edit, still verify that it does not make the README inaccurate; do not add no-op wording solely to touch the file.
- Keep the README concise and user-oriented. Put detailed maintainer release procedures in `docs/releases.md` and web-specific operations in `apps/web/README.md`.
- Keep current behavior and roadmap sections distinct, especially for features that are not implemented yet.

## Validation

- Run `npm run check` for the default repository gate. It includes JS/TS/CSS lint and formatting, Python ruff/unit tests, release-version/script tests, web tests, and the production web build + typecheck.
- For Rust changes, also run `cargo fmt --all -- --check`, `cargo test --workspace`, and `cargo clippy --workspace --all-targets -- -D warnings`, plus the same three checks with `--manifest-path apps/native/windows/Cargo.toml` (on Windows) and `--manifest-path apps/native/gtk/Cargo.toml` (on Linux) when touching those hosts.
- For performance work, report absolute costs as well as percentages. A small absolute slowdown can be acceptable for a much larger gain elsewhere; disclose the tradeoff for review instead of treating every timing regression as a blocker. Preserve behavior and output.
- For Docker changes, build the image when Docker is available. If it is unavailable, validate the affected build stages directly and report that limitation.
- Report exactly which checks ran and any checks that could not run.

## Shipping

`main` automatically deploys the web/API and publishes signed native desktop
releases when native or shared desktop files have unpublished changes. Ship
small, watch it land, and fix forward.

Before you push:

- Run the local checks for what you changed (Validation above) and build what
  you touched. CI on `main` is a signal, not a gate. Nothing waits for it, so
  it cannot stop a mistake from reaching users.
- Push only what you would be happy for users to have right now, and keep
  every commit deployable.
- Write database migrations to be additive and backward compatible. The API
  applies them on startup, while the previous web still runs against it. Leave
  dropping or rewriting data to a later, owner-approved change.
- Push a branch and open a draft pull request instead of pushing to `main`
  when:
  - the work is unfinished and you have to stop (session ending, disk full,
    missing toolchain). The draft PR is the handoff: say what is done and what
    is left.
  - it needs a product decision the maintainer hasn't made.
  - it is irreversible: destructive or data-rewriting migrations, deleting
    data or infrastructure, rotating secrets. Ask the owner first.

Push and deploy:

- Push with `git pull --rebase origin main` (rerun checks if that pulled in
  changes to code you touched), then `git push origin HEAD:main`, and retry
  the same way if the push is rejected. Never force-push `main` or rewrite
  other agents' commits. Write a concise commit message covering what changed,
  why, and what was verified.
- Never put literal CI-skip directives in commit messages, even to explain
  them: `CI` and the image builds would silently not run, leaving no image to
  deploy for that SHA.
- Every push to `main` runs:
  - `CI`: about 10 minutes, covering frontend, account API, Rust on
    macOS/Windows/Linux, Native GTK4 checks, Native Windows checks, and fast
    native wgpu checks. The newest waiting push replaces older waiting ones.
  - `AWS image` (web) and `AWS API image`: about 2 minutes each, no path
    filters.
  - `Native Windows shortcut ownership`, when `shortcuts.rs` changes.

  `Native macOS workbench` and CI's unsigned installer builds run nightly and on
  demand; `Native wgpu workbench` runs on demand (`workflow_dispatch`). Dispatch
  them (`gh workflow run <file> --repo joswayski/captures --ref main`) only when
  a native GUI or platform change needs that check before the nightly run.
- Each image run then dispatches `Ship` in `joswayski/infrastructure`. Ship
  rolls production forward to the newest published images on `main`:
  - in order: API, then web;
  - never backwards;
  - holding the web while a newer API build is still running or failed.

  You don't coordinate deploys with other agents or the maintainer. Ship
  serializes them. If the image run's "Ship to production" step says Ship is
  not configured, dispatch it yourself once your image runs succeed.
  Dispatching again is harmless:
  `gh workflow run ship.yml --repo joswayski/infrastructure --ref main -f repository=captures`.
  Don't run `deploy-captures*.yml` for routine changes.
- Infrastructure or secrets the change needs go to `joswayski/infrastructure`
  first, following that repository's guidance.
- Desktop apps: `release.yml` (Captures Release) runs on main pushes, skips builds
  without unpublished native/shared desktop changes, and publishes dated native
  releases after its quality, signing and complete-package gates. It pins the triggering
  commit; the newest pending request replaces older pending requests. Manual
  dispatch remains for rebuilds and channel refreshes. Successful releases advance
  public downloads and updater metadata automatically. The egui/wgpu workbench and
  unsigned packages never ship; prove updater changes on the native staging feed
  first (see `docs/releases.md`).
- Watch it land. `SHA` is your pushed commit:
  - its runs: `gh run list --repo joswayski/captures --commit "$SHA"`, then
    `gh run watch <id> --repo joswayski/captures --exit-status`;
  - Ship runs: `gh run list --repo joswayski/infrastructure --workflow ship.yml --limit 3`.
    Each run's summary says what shipped and what waits.

  Report what reached production (your `SHA` or a newer one). Without `gh`,
  use the GitHub MCP Actions tools; Claude sessions need
  `joswayski/infrastructure` added to dispatch Ship.

When something breaks:

- If `CI`, an image build or Ship fails, fix it forward with another commit.
  If the fix will take more than a few minutes, `git revert` the bad commit
  and push; Ship deploys the revert like any other commit.
- A deploy workflow's `rollback_from_sha` gives immediate relief, but only
  until the next Ship rolls forward again. Always follow it with a revert or
  fix.
