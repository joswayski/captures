//! Host-independent mini-preview placement and visibility policy.

use captures_settings::MiniPreviewPlacement;
use serde::{Deserialize, Serialize};

pub const THUMBNAIL_WIDTH: f64 = 340.0;
pub const THUMBNAIL_CARD_HEIGHT: f64 = 160.0;
pub const THUMBNAIL_GAP: f64 = 16.0;
pub const THUMBNAIL_PADDING: f64 = 28.0;
pub const THUMBNAIL_CONTROL_GUTTER: f64 = 52.0;

/// Extra logical pixels to keep the stack clear of system chrome.
/// Applied on every platform so previews never sit flush against a dock/taskbar.
pub const THUMBNAIL_SYSTEM_CHROME_GAP: f64 = 12.0;

/// When the work area reaches the monitor bottom (auto-hide taskbar/dock/panel),
/// reserve this many logical pixels so revealing chrome cannot cover cards.
pub const THUMBNAIL_AUTO_HIDE_RESERVE: f64 = 48.0;

pub const PREVIEW_DROP_REJECT_MS: u64 = 420;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewDropLanding {
    PreviewStack,
    AppWindow,
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreviewDragOutcome {
    Retain,
    Reject,
    Dismiss,
}

/// Reject a self-drop even when the OS refuses COPY, as shipping does.
/// Only an accepted external COPY dismisses; other cancellations retain.
pub fn preview_drag_outcome(accepted: bool, landing: PreviewDropLanding) -> PreviewDragOutcome {
    match (landing, accepted) {
        (PreviewDropLanding::PreviewStack, _) => PreviewDragOutcome::Reject,
        (PreviewDropLanding::External, true) => PreviewDragOutcome::Dismiss,
        _ => PreviewDragOutcome::Retain,
    }
}

/// Session-only preview membership, oldest first. Removing a preview never
/// removes a history entry or file. Hosts retain media resources keyed by ID.
#[derive(Default)]
pub struct PreviewStack {
    ids: Vec<String>,
    collapsed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewCardLayout {
    /// Logical top-left position in the unscrolled stack content.
    pub y: f64,
    /// Newest is depth zero and must paint above older cards when collapsed.
    pub depth: usize,
    pub interactive: bool,
}

impl PreviewStack {
    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    /// Duplicate delivery neither reorders an existing card nor expands a pile.
    pub fn insert(&mut self, id: String) -> bool {
        if id.is_empty() || self.ids.contains(&id) {
            return false;
        }
        self.ids.push(id);
        true
    }

    /// Put a removed card back at `index` (clamped), as shipping unlocks a
    /// card whose exit action failed. A card already present stays put.
    pub fn restore(&mut self, id: String, index: usize) -> bool {
        if id.is_empty() || self.ids.contains(&id) {
            return false;
        }
        let index = index.min(self.ids.len());
        self.ids.insert(index, id);
        true
    }

    /// Move a card to chronological `index` (clamped), as a drag within the
    /// stack reorders it. False when the card is absent or already there.
    pub fn move_card(&mut self, id: &str, index: usize) -> bool {
        let Some(from) = self.ids.iter().position(|existing| existing == id) else {
            return false;
        };
        let index = index.min(self.ids.len() - 1);
        if from == index {
            return false;
        }
        let card = self.ids.remove(from);
        self.ids.insert(index, card);
        true
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.ids.len();
        self.ids.retain(|existing| existing != id);
        if self.ids.is_empty() {
            self.collapsed = false;
        }
        self.ids.len() != before
    }

    /// Clear the caller's snapshot only: a capture arriving later must survive.
    pub fn remove_all(&mut self, ids: &[String]) -> usize {
        let before = self.ids.len();
        self.ids.retain(|existing| !ids.contains(existing));
        if self.ids.is_empty() {
            self.collapsed = false;
        }
        before - self.ids.len()
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn set_collapsed(&mut self, collapsed: bool) {
        self.collapsed = collapsed && !self.ids.is_empty();
    }

    /// Unclamped document height, including the shared control gutter. Native
    /// window height may be smaller; scroll the document rather than its toolbar.
    pub fn content_height(&self) -> f64 {
        if self.ids.is_empty() {
            0.0
        } else if self.collapsed {
            collapsed_frame_height(self.ids.len())
        } else {
            stack_height(self.ids.len())
        }
    }

    /// Index is chronological, never visual. Top-anchored expanded piles put
    /// newest first; collapsed piles draw oldest first and newest on top.
    /// Hosts clip/scroll expanded content rather than capping membership.
    pub fn card_layout(&self, index: usize, top_anchor: bool) -> Option<PreviewCardLayout> {
        self.card_layout_hovered(index, top_anchor, false)
    }

    /// Collapsed hover uses the shipping fan spacing while keeping depth zero
    /// fixed. Expanded layout is independent of hover.
    pub fn card_layout_hovered(
        &self,
        index: usize,
        top_anchor: bool,
        hovered: bool,
    ) -> Option<PreviewCardLayout> {
        card_layout_in(self.ids.len(), index, self.collapsed, top_anchor, hovered)
    }
}

/// Layout of chronological `index` in a stack of `count` cards, for hosts
/// that keep exiting cards in their slots (see `preview_motion::StackExits`).
pub fn card_layout_in(
    count: usize,
    index: usize,
    collapsed: bool,
    top_anchor: bool,
    hovered: bool,
) -> Option<PreviewCardLayout> {
    let depth = count.checked_sub(index.checked_add(1)?)?;
    let y = if collapsed {
        let direction = if top_anchor { 1.0 } else { -1.0 };
        collapsed_padding(count) + direction * collapsed_peek(depth + 1, hovered)
    } else {
        let (padding, slot) = if top_anchor {
            (THUMBNAIL_CONTROL_GUTTER, depth)
        } else {
            (THUMBNAIL_PADDING, index)
        };
        padding + slot as f64 * (THUMBNAIL_CARD_HEIGHT + THUMBNAIL_GAP)
    };
    Some(PreviewCardLayout {
        y,
        depth,
        interactive: !collapsed || depth == 0,
    })
}

/// Which edge of the visible pile stays put when the stack opens or closes.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailStackAnchor {
    #[default]
    Bottom,
    Top,
}

impl ThumbnailStackAnchor {
    pub const fn is_top(self) -> bool {
        matches!(self, Self::Top)
    }
}

impl From<MiniPreviewPlacement> for ThumbnailStackAnchor {
    fn from(placement: MiniPreviewPlacement) -> Self {
        if placement.is_top() {
            Self::Top
        } else {
            Self::Bottom
        }
    }
}

/// Session-only: last user-dragged position of the mini-preview pile.
///
/// `edge` is the anchored edge of the visible pile in logical pixels: the
/// pile bottom when `anchor` is bottom, or the pile top when it is top.
#[derive(Clone, Copy, Debug)]
pub struct ThumbnailStackOrigin {
    pub x: f64,
    pub edge: f64,
    pub anchor: ThumbnailStackAnchor,
}

#[derive(Default)]
pub struct ThumbnailVisibility {
    next_capture_generation: u64,
    suppressed_capture_generation: Option<u64>,
    pending_artifact_id: Option<String>,
    capture_ui_suppressed: bool,
    /// Session-only: the user parked the stack behind the restore chip.
    user_collapsed: bool,
    stack_origin: Option<ThumbnailStackOrigin>,
}

impl ThumbnailVisibility {
    pub fn begin_capture(&mut self) -> Option<u64> {
        if self.suppressed_capture_generation.is_some() && self.pending_artifact_id.is_none() {
            return None;
        }
        self.next_capture_generation = self.next_capture_generation.wrapping_add(1);
        self.suppressed_capture_generation = Some(self.next_capture_generation);
        self.pending_artifact_id = None;
        Some(self.next_capture_generation)
    }

    pub fn wait_for_artifact(&mut self, capture_generation: u64, artifact_id: String) -> bool {
        if self.suppressed_capture_generation != Some(capture_generation) {
            return false;
        }
        self.pending_artifact_id = Some(artifact_id);
        true
    }

    pub fn mark_artifact_ready(&mut self, artifact_id: &str) -> bool {
        if self.pending_artifact_id.as_deref() != Some(artifact_id) {
            return false;
        }
        self.pending_artifact_id = None;
        self.suppressed_capture_generation = None;
        // Un-hide the stack so the new shot lands on the pile. Leave parking
        // alone: auto-expanding resized the window to the expanded bar while
        // the webview stayed collapsed, which pinned drag to that bar's top.
        true
    }

    pub fn is_waiting_for_artifact(&self, artifact_id: &str) -> bool {
        self.pending_artifact_id.as_deref() == Some(artifact_id)
    }

    pub fn restore_capture(&mut self, capture_generation: u64) -> bool {
        if self.suppressed_capture_generation != Some(capture_generation) {
            return false;
        }
        self.suppressed_capture_generation = None;
        self.pending_artifact_id = None;
        true
    }

    pub fn stop_waiting_for_artifact(&mut self) -> bool {
        if self.pending_artifact_id.is_none() {
            return false;
        }
        self.suppressed_capture_generation = None;
        self.pending_artifact_id = None;
        true
    }

    pub fn suppress_for_capture_ui(&mut self) {
        self.capture_ui_suppressed = true;
    }

    pub fn restore_capture_ui(&mut self) {
        self.capture_ui_suppressed = false;
    }

    pub fn collapse(&mut self) {
        self.user_collapsed = true;
    }

    pub fn expand(&mut self) {
        self.user_collapsed = false;
    }

    pub fn reset_session_placement(&mut self) {
        self.user_collapsed = false;
        self.stack_origin = None;
    }

    pub fn set_stack_origin(&mut self, origin: ThumbnailStackOrigin) {
        self.stack_origin = Some(origin);
    }

    pub fn stack_origin(&self) -> Option<ThumbnailStackOrigin> {
        self.stack_origin
    }

    pub fn clear_stack_origin(&mut self) {
        self.stack_origin = None;
    }

    pub fn is_collapsed(&self) -> bool {
        self.user_collapsed
    }

    pub fn is_suppressed(&self) -> bool {
        self.suppressed_capture_generation.is_some() || self.capture_ui_suppressed
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbnailCollapsedWindowPosition {
    pub x: f64,
    pub frame_y: f64,
    pub front_y: f64,
    pub content_y: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ThumbnailMonitorBounds {
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: u32,
    pub work_height: u32,
    pub full_x: i32,
    pub full_y: i32,
    pub full_width: u32,
    pub full_height: u32,
    pub scale_factor: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct ThumbnailWorkArea {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub top_gap: f64,
    pub bottom_gap: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbnailWindowGeometry {
    pub x: f64,
    pub y: f64,
    pub height: f64,
    pub anchor: ThumbnailStackAnchor,
}

pub fn stack_should_be_visible(
    count: usize,
    suppressed: bool,
    show_mini_previews: bool,
    include_mini_previews_in_captures: bool,
) -> bool {
    // Capture flows suppress the stack so it does not appear in screenshots or
    // recordings. Opting in keeps it visible for self-capture / feedback.
    count > 0 && show_mini_previews && (!suppressed || include_mini_previews_in_captures)
}

pub fn visible_window_height(desired: f64, current: Option<f64>, preserve_current: bool) -> f64 {
    match (preserve_current, current) {
        (true, Some(current)) => desired.max(current),
        _ => desired,
    }
}

/// Place the visible collapsed pile within a retained, potentially much taller
/// WebView frame. The native frame stays inside the work area while the card
/// moves through its empty space, avoiding AppKit's off-screen frame clamp.
pub fn collapsed_window_position(
    x: f64,
    front_y: f64,
    frame_height: f64,
    padding: f64,
    work: ThumbnailWorkArea,
) -> ThumbnailCollapsedWindowPosition {
    let min_x = work.left;
    let max_x = (work.left + work.width - THUMBNAIL_WIDTH).max(min_x);
    let work_bottom = work.top + work.height - work.bottom_gap;
    let min_front_y = work.top + THUMBNAIL_CONTROL_GUTTER;
    let max_front_y =
        (work_bottom - THUMBNAIL_CARD_HEIGHT - THUMBNAIL_CONTROL_GUTTER).max(min_front_y);
    let front_y = front_y.clamp(min_front_y, max_front_y);
    let frame_height = frame_height.max(THUMBNAIL_CARD_HEIGHT + 2.0 * padding);
    let min_frame_y = work.top;
    let max_frame_y = (work_bottom - frame_height).max(min_frame_y);
    let bottom_content_y = (frame_height - padding - THUMBNAIL_CARD_HEIGHT).max(padding);
    let frame_y = (front_y - bottom_content_y).clamp(min_frame_y, max_frame_y);

    ThumbnailCollapsedWindowPosition {
        x: x.clamp(min_x, max_x),
        frame_y,
        front_y,
        content_y: front_y - frame_y,
    }
}

pub fn stack_pose_depth(depth: f64) -> f64 {
    // Keep in sync with thumbnailStackPoseDepth in thumbnailLayout.ts.
    const RECEDE: f64 = 0.55;
    const EASE_K: f64 = 24.0;
    if depth <= 0.0 {
        0.0
    } else {
        depth * (EASE_K + RECEDE * depth) / (depth + EASE_K)
    }
}

/// Shipping compact-card overlay, painted with `glass-strong-solid`. The front
/// stays unmodified; deep piles cap the shade rather than hiding older images.
pub fn collapsed_dim_opacity(depth: usize) -> f64 {
    (stack_pose_depth(depth as f64) * 0.14).min(0.72)
}

pub fn collapsed_peek(count: usize, hovered: bool) -> f64 {
    let extra = count.saturating_sub(1) as f64;
    let pose = stack_pose_depth(extra);
    // Keep in sync with THUMBNAIL_STACK_IDLE_PEEK_PX / HOVER_PEEK_PX.
    pose * if hovered { 16.0 } else { 13.0 }
}

pub fn collapsed_padding(count: usize) -> f64 {
    (collapsed_peek(count.max(1), true) + THUMBNAIL_PADDING).max(THUMBNAIL_CONTROL_GUTTER)
}

pub fn collapsed_frame_height(count: usize) -> f64 {
    THUMBNAIL_CARD_HEIGHT + 2.0 * collapsed_padding(count)
}

/// Vertical extensions `(above, below)` past the front card for the collapsed
/// pile's hit target (`.thumbnail-collapsed-hit-target`), in logical pixels.
///
/// Covers the projected rear cards at their resting (`hovered = false`) or
/// fanned (`hovered = true`) pose, clamped inside [`collapsed_padding`], so
/// hovering, dragging or clicking any peeking card reaches the pile without
/// leaving an invisible dead zone past the top or bottom edge.
pub fn collapsed_hit_target_extents(
    count: usize,
    hovered: bool,
    gravity: f64,
    top_anchor: bool,
) -> (f64, f64) {
    if count <= 1 {
        return (0.0, 0.0);
    }
    let half_w = THUMBNAIL_WIDTH / 2.0;
    let half_h = THUMBNAIL_CARD_HEIGHT / 2.0;
    let max_extent = collapsed_padding(count);
    let mut above = 0.0_f64;
    let mut below = 0.0_f64;
    for depth in 1..count {
        let pose = pile_pose("", depth, hovered, gravity, top_anchor, (0.0, 0.0));
        for &(u, v) in &[
            (-half_w, -half_h),
            (half_w, -half_h),
            (-half_w, half_h),
            (half_w, half_h),
        ] {
            let (_, py) = project_card_point(&pose.projection, u, v);
            let y = pose.dy + py;
            above = above.max((-half_h - y).max(0.0));
            below = below.max((y - half_h).max(0.0));
        }
    }
    (above.min(max_extent), below.min(max_extent))
}

/// Shipping `THUMBNAIL_STACK_LAYER_ROTATION_{MIN,MAX}_DEG`: loose-paper spin
/// of each rear card, faded out toward the top and bottom screen edges.
pub const STACK_LAYER_ROTATION_MIN_DEG: f64 = 2.7;
pub const STACK_LAYER_ROTATION_MAX_DEG: f64 = 3.0;
/// Shipping `THUMBNAIL_STACK_PEEK_JITTER_PX` / `_DECAY`.
pub const STACK_PEEK_JITTER_PX: f64 = 0.4;
pub const STACK_PEEK_JITTER_DECAY: f64 = 0.58;
/// `.thumbnail-stack { perspective: 900px }`.
pub const STACK_PERSPECTIVE_PX: f64 = 900.0;
/// Shipping `THUMBNAIL_COLLAPSED_TRAVEL_HEIGHT_PX`: front card plus both gutters.
pub const THUMBNAIL_COLLAPSED_TRAVEL_HEIGHT: f64 =
    THUMBNAIL_CARD_HEIGHT + 2.0 * THUMBNAIL_CONTROL_GUTTER;

/// Shipping `thumbnailStackLayerRotationDeg`: a stable signed 2.7–3° per
/// capture id (FNV-1a over UTF-16 units, like `charCodeAt`). Front: 0.
pub fn stack_layer_rotation_deg(id: &str, depth: usize) -> f64 {
    if depth == 0 {
        return 0.0;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for unit in id.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let sign = if hash & 1 == 1 { 1.0 } else { -1.0 };
    let magnitude = STACK_LAYER_ROTATION_MIN_DEG
        + f64::from(hash >> 1) / 2f64.powi(31)
            * (STACK_LAYER_ROTATION_MAX_DEG - STACK_LAYER_ROTATION_MIN_DEG);
    (sign * magnitude * 1000.0).round() / 1000.0
}

/// Shipping `thumbnailStackPeekJitterPx`: a tiny deterministic signed nudge
/// so peeks are not an even ruler, damped toward the back of the pile.
pub fn stack_peek_jitter(depth: usize) -> f64 {
    if depth == 0 {
        return 0.0;
    }
    // JS: Math.imul(depth * 0x9e3779b1 ^ 0x7f4a7c15, 0x85ebca6b) >>> 0.
    let spread = (depth as u64).wrapping_mul(0x9e37_79b1) as u32;
    let hashed = (spread ^ 0x7f4a_7c15).wrapping_mul(0x85eb_ca6b);
    let unit = f64::from(hashed) / 2f64.powi(32) * 2.0 - 1.0;
    unit * STACK_PEEK_JITTER_PX * STACK_PEEK_JITTER_DECAY.powi(depth as i32 - 1)
}

/// Shipping `thumbnailStackGravityFromWorkArea`: -1 at the top of the
/// travel, 0 at the vertical middle, 1 at the bottom.
pub fn stack_gravity_from_work_area(
    pile_bottom: f64,
    work_top: f64,
    work_height: f64,
    content_height: f64,
    bottom_gap: f64,
) -> f64 {
    let work_bottom = work_top + work_height - bottom_gap.max(0.0);
    let pile_top = work_top + content_height.max(0.0);
    let travel = work_bottom - pile_top;
    if travel <= 1.0 || !pile_bottom.is_finite() {
        return 1.0;
    }
    (2.0 * (pile_bottom - pile_top) / travel - 1.0).clamp(-1.0, 1.0)
}

/// Gravity of a collapsed pile. Placement piles sit at ±1 (shipping
/// `thumbnailStackGravityFromPlacement`); a dragged pile uses its position.
pub fn collapsed_stack_gravity(
    bounds: ThumbnailMonitorBounds,
    count: usize,
    origin: Option<ThumbnailStackOrigin>,
    placement: MiniPreviewPlacement,
) -> f64 {
    let Some(origin) = origin else {
        return if placement.is_top() { -1.0 } else { 1.0 };
    };
    let geometry = thumbnail_geometry(bounds, count, true, Some(origin), placement);
    let work = work_area(bounds);
    let front_y = geometry.y + collapsed_padding(count);
    stack_gravity_from_work_area(
        front_y + THUMBNAIL_CARD_HEIGHT + THUMBNAIL_CONTROL_GUTTER,
        work.top,
        work.height,
        THUMBNAIL_COLLAPSED_TRAVEL_HEIGHT,
        work.bottom_gap,
    )
}

/// Drag a native compact frame without moving the front card when its expansion
/// anchor changes. Shipping switches anchor/side at ±0.2, retaining the previous
/// direction through the middle band. Preferences remain the session default.
pub fn move_collapsed_stack(
    bounds: ThumbnailMonitorBounds,
    count: usize,
    x: f64,
    y: f64,
    placement: MiniPreviewPlacement,
) -> (ThumbnailStackOrigin, MiniPreviewPlacement) {
    let padding = collapsed_padding(count);
    let edge_offset = padding
        + if placement.is_top() {
            -THUMBNAIL_CONTROL_GUTTER
        } else {
            THUMBNAIL_CARD_HEIGHT + THUMBNAIL_CONTROL_GUTTER
        };
    let mut origin = ThumbnailStackOrigin {
        x,
        edge: y + edge_offset,
        anchor: placement.into(),
    };
    let geometry = thumbnail_geometry(bounds, count, true, Some(origin), placement);
    origin.x = geometry.x;
    origin.edge = geometry.y + edge_offset;
    let gravity = collapsed_stack_gravity(bounds, count, Some(origin), placement);
    let work = work_area(bounds);
    let bias = 2.0 * (geometry.x - work.left) / (work.width - THUMBNAIL_WIDTH).max(1.0) - 1.0;
    let top = if placement.is_top() {
        gravity < 0.2
    } else {
        gravity <= -0.2
    };
    let right = if placement.is_right() {
        bias > -0.2
    } else {
        bias >= 0.2
    };
    let next = match (top, right) {
        (true, false) => MiniPreviewPlacement::TopLeft,
        (true, true) => MiniPreviewPlacement::TopRight,
        (false, false) => MiniPreviewPlacement::BottomLeft,
        (false, true) => MiniPreviewPlacement::BottomRight,
    };
    origin.anchor = next.into();
    origin.edge = geometry.y
        + padding
        + if top {
            -THUMBNAIL_CONTROL_GUTTER
        } else {
            THUMBNAIL_CARD_HEIGHT + THUMBNAIL_CONTROL_GUTTER
        };
    (origin, next)
}

/// A rear card's shipping 3D pile pose on the 2D screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CollapsedCardPose {
    /// Card centre offset from the front card's centre (y down).
    pub dx: f64,
    pub dy: f64,
    /// Card centre offset from this card's [`card_layout_in`] slot, which
    /// only offsets rear cards by the plain peek. Hosts translate by this.
    pub slot_dy: f64,
    /// Clockwise, like CSS `rotateZ`.
    pub rotation_deg: f64,
    pub scale_x: f64,
    /// Includes the `rotateX` tilt, flattened to its vertical foreshortening.
    pub scale_y: f64,
    /// The whole shipping 3D pose as a 2D projective map (row-major 3×3,
    /// column vectors): a card point `(u, v, 1)`, relative to the card
    /// centre with y down, maps to `(x, y, w)`, and `(x / w, y / w)` is its
    /// offset from the posed centre (`dx`, `dy`). Unlike `scale_y`, this keeps
    /// the `rotateX` tilt's keystone: the edge away from the anchor leans
    /// toward the viewer and draws slightly wider.
    pub projection: [f64; 9],
    /// [`collapsed_media_blur`] for this depth and fan state.
    pub media_blur: f64,
}

/// The identity [`CollapsedCardPose::projection`].
pub const IDENTITY_PROJECTION: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Map a card-local point (from the card centre, y down) through a
/// [`CollapsedCardPose::projection`] to its offset from the posed centre.
pub fn project_card_point(projection: &[f64; 9], u: f64, v: f64) -> (f64, f64) {
    let [a, b, c, d, e, f, g, h, i] = *projection;
    let w = g * u + h * v + i;
    ((a * u + b * v + c) / w, (d * u + e * v + f) / w)
}

/// Shipping rear-card media blur, `.thumbnail-stack-minimized .thumbnail-media
/// { filter: blur(calc(var(--thumbnail-stack-pose) * 1.15px)) }`, and the
/// hovered fan's `* 0.75px`. The front card stays sharp.
pub fn collapsed_media_blur(depth: usize, hovered: bool) -> f64 {
    stack_pose_depth(depth as f64) * if hovered { 0.75 } else { 1.15 }
}

/// Shipping `--thumbnail-stack-rest-transform` / `-hover-transform`:
/// `translate3d(pd·dx, (pd·-peek + jitter)·gravity, pd·z) rotateZ(spin·
/// proximity) rotateX(pd·tilt) scale(1 - pd·k + pd·proximity·k)` about the
/// card's anchored edge, seen through `perspective: 900px` centred on the
/// front card. `projection` carries the whole pose, keystone included;
/// `scale_x`/`scale_y`/`rotation_deg` remain its flattened affine summary.
/// `pd` is [`stack_pose_depth`].
pub fn collapsed_card_pose(
    id: &str,
    depth: usize,
    hovered: bool,
    gravity: f64,
    top_anchor: bool,
) -> CollapsedCardPose {
    pile_pose(id, depth, hovered, gravity, top_anchor, (0.0, 0.0))
}

/// Shipping `.thumbnail-stack-dragging.thumbnail-stack-drag-sway` while the
/// pile is carried: the fanned pose plus the velocity lean
/// (`--thumbnail-drag-sway-x/-y`, see
/// [`crate::preview_motion::DragSway`]): `translateX += sway.x · pd · 0.7`,
/// `translateY += sway.y · pd · 0.2 · gravity` and
/// `rotateZ += sway.x · pd · 0.12deg`, about each card's anchored edge.
pub fn collapsed_card_sway_pose(
    id: &str,
    depth: usize,
    gravity: f64,
    top_anchor: bool,
    sway: (f64, f64),
) -> CollapsedCardPose {
    pile_pose(id, depth, true, gravity, top_anchor, sway)
}

fn pile_pose(
    id: &str,
    depth: usize,
    hovered: bool,
    gravity: f64,
    top_anchor: bool,
    (sway_x, sway_y): (f64, f64),
) -> CollapsedCardPose {
    if depth == 0 {
        return CollapsedCardPose {
            scale_x: 1.0,
            scale_y: 1.0,
            projection: IDENTITY_PROJECTION,
            ..CollapsedCardPose::default()
        };
    }
    let (dx_k, peek, z_k, tilt_k, scale_k) = if hovered {
        (-0.6, 16.0, -18.0, -0.7, 0.02)
    } else {
        (-0.8, 13.0, -24.0, -0.8, 0.025)
    };
    let gravity = if gravity.is_finite() {
        gravity.clamp(-1.0, 1.0)
    } else {
        1.0
    };
    let proximity = 1.0 - gravity.abs();
    let expand_sign = if top_anchor { -1.0 } else { 1.0 };
    let pd = stack_pose_depth(depth as f64);
    let (tx, ty, tz) = (
        pd * dx_k + sway_x * pd * 0.7,
        (-pd * peek + stack_peek_jitter(depth) + sway_y * pd * 0.2) * gravity,
        pd * z_k,
    );
    let spin = (stack_layer_rotation_deg(id, depth) * proximity + sway_x * pd * 0.12).to_radians();
    let tilt = (pd * tilt_k * expand_sign).to_radians();
    let scale = 1.0 - pd * scale_k + pd * proximity * scale_k;
    // `transform-origin: 50% calc(50% * (1 + sign))`: the anchored edge.
    let origin_y = expand_sign * THUMBNAIL_CARD_HEIGHT / 2.0;
    // Card centre relative to that origin, then S, rotateX, rotateZ, T.
    let local_y = -origin_y * scale;
    let (tilted_y, tilted_z) = (local_y * tilt.cos(), local_y * tilt.sin());
    let (rotated_x, rotated_y) = (-tilted_y * spin.sin(), tilted_y * spin.cos());
    let centre = (tx + rotated_x, origin_y + ty + rotated_y, tz + tilted_z);
    let projection = STACK_PERSPECTIVE_PX / (STACK_PERSPECTIVE_PX - centre.2);
    let (dx, dy) = (centre.0 * projection, centre.1 * projection);
    let slot = if top_anchor { 1.0 } else { -1.0 } * collapsed_peek(depth + 1, hovered);
    // Every card point `q` (from the card centre) lands at
    // `T + origin + Rz·Rx·S·(q - origin)`, then `perspective` divides by
    // `(P - z) / P`. Rows act on `(u, v, 1)`.
    let (sin_spin, cos_spin) = spin.sin_cos();
    let (sin_tilt, cos_tilt) = tilt.sin_cos();
    let perspective = STACK_PERSPECTIVE_PX;
    let x_row = [
        scale * cos_spin,
        -scale * cos_tilt * sin_spin,
        tx + scale * cos_tilt * sin_spin * origin_y,
    ];
    let y_row = [
        scale * sin_spin,
        scale * cos_tilt * cos_spin,
        origin_y + ty - scale * cos_tilt * cos_spin * origin_y,
    ];
    let w_row = [
        0.0,
        -scale * sin_tilt / perspective,
        (perspective - tz + scale * sin_tilt * origin_y) / perspective,
    ];
    // Offsets from the posed centre, normalised so the centre has w = 1.
    let w0 = w_row[2];
    let mut matrix = [0.0; 9];
    for column in 0..3 {
        matrix[column] = (x_row[column] - dx * w_row[column]) / w0;
        matrix[3 + column] = (y_row[column] - dy * w_row[column]) / w0;
        matrix[6 + column] = w_row[column] / w0;
    }
    CollapsedCardPose {
        dx,
        dy,
        slot_dy: dy - slot,
        rotation_deg: spin.to_degrees(),
        scale_x: projection * scale,
        scale_y: projection * scale * tilt.cos(),
        projection: matrix,
        media_blur: collapsed_media_blur(depth, hovered),
    }
}

fn collapsed_virtual_y(front_y: f64, frame_height: f64, anchor: ThumbnailStackAnchor) -> f64 {
    if anchor.is_top() {
        front_y - THUMBNAIL_CONTROL_GUTTER
    } else {
        front_y + THUMBNAIL_CARD_HEIGHT + THUMBNAIL_CONTROL_GUTTER - frame_height
    }
}

fn collapsed_front_y(virtual_y: f64, frame_height: f64, anchor: ThumbnailStackAnchor) -> f64 {
    if anchor.is_top() {
        virtual_y + THUMBNAIL_CONTROL_GUTTER
    } else {
        virtual_y + frame_height - THUMBNAIL_CARD_HEIGHT - THUMBNAIL_CONTROL_GUTTER
    }
}

pub fn stack_height(count: usize) -> f64 {
    let cards = count.max(1) as f64;
    THUMBNAIL_PADDING
        + THUMBNAIL_CONTROL_GUTTER
        + cards * THUMBNAIL_CARD_HEIGHT
        + (cards - 1.0) * THUMBNAIL_GAP
}

pub fn work_area(bounds: ThumbnailMonitorBounds) -> ThumbnailWorkArea {
    let scale = bounds.scale_factor.max(1.0);
    let left = f64::from(bounds.work_x) / scale;
    let top = f64::from(bounds.work_y) / scale;
    let width = f64::from(bounds.work_width) / scale;
    let mut height = f64::from(bounds.work_height) / scale;

    // Auto-hide taskbars/docks leave the work area flush with the monitor's
    // bottom edge. Compare bottom edges instead of whole rectangles: macOS
    // still excludes its top menu bar, so its work area never equals the full
    // monitor even when an auto-hidden bottom Dock is unreserved.
    let work_bottom = i64::from(bounds.work_y) + i64::from(bounds.work_height);
    let full_bottom = i64::from(bounds.full_y) + i64::from(bounds.full_height);
    let work_spans_full_width =
        bounds.work_x == bounds.full_x && bounds.work_width == bounds.full_width;
    if work_bottom == full_bottom && work_spans_full_width {
        let bottom_reserve = THUMBNAIL_AUTO_HIDE_RESERVE.min((height * 0.12).max(0.0));
        height = (height - bottom_reserve).max(1.0);
    }

    ThumbnailWorkArea {
        left,
        top,
        width,
        height,
        top_gap: THUMBNAIL_SYSTEM_CHROME_GAP,
        bottom_gap: THUMBNAIL_SYSTEM_CHROME_GAP,
    }
}

/// Keep the visible pile in the work area.
///
/// Collapsed macOS/Linux windows stay at their expanded height so WebKit does
/// not blank cards. Bottom piles sit at the bottom of that frame (empty chrome
/// may leave the work area above so the stack can reach the top). Top piles
/// sit at the top so peek-down has room; empty chrome may leave below so the
/// stack can still reach the bottom.
pub fn clamp_aligned_frame(
    x: f64,
    y: f64,
    frame_height: f64,
    content_height: f64,
    work: ThumbnailWorkArea,
    anchor: ThumbnailStackAnchor,
) -> (f64, f64) {
    let content_height = content_height.min(frame_height).max(0.0);
    let slack = (frame_height - content_height).max(0.0);
    let min_x = work.left;
    let max_x = (work.left + work.width - THUMBNAIL_WIDTH).max(min_x);
    let (min_y, max_y) = if anchor.is_top() {
        let min_y = work.top;
        let max_y = (work.top + work.height - work.bottom_gap - content_height).max(min_y);
        (min_y, max_y)
    } else {
        let min_y = work.top - slack;
        let max_y = (work.top + work.height - work.bottom_gap - frame_height).max(min_y);
        (min_y, max_y)
    };
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

pub fn window_top(
    desired_y: f64,
    frame_height: f64,
    content_height: f64,
    anchor: ThumbnailStackAnchor,
) -> f64 {
    if anchor.is_top() {
        desired_y
    } else {
        desired_y - (frame_height - content_height)
    }
}

pub fn thumbnail_geometry(
    bounds: ThumbnailMonitorBounds,
    count: usize,
    collapsed: bool,
    origin: Option<ThumbnailStackOrigin>,
    placement: MiniPreviewPlacement,
) -> ThumbnailWindowGeometry {
    let work = work_area(bounds);
    let available_height = (work.height - work.bottom_gap - THUMBNAIL_PADDING).max(1.0);
    let stack_height = if collapsed {
        collapsed_frame_height(count)
    } else {
        stack_height(count).min(available_height)
    };
    let default_x = if placement.is_right() {
        (work.left + work.width - THUMBNAIL_WIDTH).max(work.left)
    } else {
        work.left
            .min(work.left + work.width - THUMBNAIL_WIDTH)
            .max(work.left)
    };
    let default_anchor = ThumbnailStackAnchor::from(placement);
    let (x, desired_y, anchor) = match origin {
        Some(origin) => {
            let desired_y = if origin.anchor.is_top() {
                origin.edge
            } else {
                origin.edge - stack_height
            };
            (origin.x, desired_y, origin.anchor)
        }
        None => {
            let desired_y = if default_anchor.is_top() {
                work.top + work.top_gap
            } else {
                work.top + work.height - work.bottom_gap - stack_height
            };
            (default_x, desired_y, default_anchor)
        }
    };
    if collapsed {
        let front_y = match origin {
            Some(origin) if origin.anchor.is_top() => origin.edge + THUMBNAIL_CONTROL_GUTTER,
            Some(origin) => origin.edge - THUMBNAIL_CARD_HEIGHT - THUMBNAIL_CONTROL_GUTTER,
            None if default_anchor.is_top() => work.top + work.top_gap + THUMBNAIL_CONTROL_GUTTER,
            None => {
                work.top + work.height
                    - work.bottom_gap
                    - THUMBNAIL_CARD_HEIGHT
                    - THUMBNAIL_CONTROL_GUTTER
            }
        };
        let virtual_y = collapsed_virtual_y(front_y, stack_height, anchor);
        let (x, virtual_y) = clamp_aligned_frame(
            x,
            virtual_y,
            stack_height,
            THUMBNAIL_CARD_HEIGHT + 2.0 * THUMBNAIL_CONTROL_GUTTER,
            work,
            anchor,
        );
        let front_y = collapsed_front_y(virtual_y, stack_height, anchor);
        let padding = collapsed_padding(count);
        return ThumbnailWindowGeometry {
            x,
            y: front_y - padding,
            height: stack_height,
            anchor: ThumbnailStackAnchor::Bottom,
        };
    }
    let (x, y) = clamp_aligned_frame(x, desired_y, stack_height, stack_height, work, anchor);
    ThumbnailWindowGeometry {
        x,
        y,
        height: stack_height,
        anchor,
    }
}

/// Compact host-native file size (`1,024` on Windows, `1,000` on macOS/Linux)
/// that drops a whole value's ".0" ("21 KB", not "21.0 KB").
pub fn format_file_size(bytes: u64) -> String {
    crate::file_size::format_file_size_compact(bytes)
}

/// Idle mini-preview metadata: the file size.
pub fn card_metadata(size_bytes: u64) -> String {
    format_file_size(size_bytes)
}

/// One card plus its gap: the distance a shipping overflow cue scrolls.
pub const THUMBNAIL_CARD_SLOT: f64 = THUMBNAIL_CARD_HEIGHT + THUMBNAIL_GAP;

/// Shipping stack toolbar copy. Clear all is an icon button with a tooltip;
/// Minimize swaps its icon for the "Collapse" label on hover/focus.
pub const STACK_CLEAR_ALL_TOOLTIP: &str = "Clear all";
pub const STACK_CLEAR_ALL_LABEL: &str = "Clear all previews";
pub const STACK_MINIMIZE_LABEL: &str = "Collapse previews";
pub const STACK_MINIMIZE_HOVER_LABEL: &str = "Collapse";
/// Width of the hovered Minimize pill (`.thumbnail-stack-minimize:hover`).
pub const STACK_MINIMIZE_HOVER_WIDTH: f64 = 92.0;

/// Which edges of an expanded, scrolled stack hide cards.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StackOverflow {
    /// Cards are hidden above the viewport (upper chevron cue).
    pub above: bool,
    /// Cards are hidden below the viewport (lower chevron cue).
    pub below: bool,
}

/// Shipping `thumbnailStackOverflow`: a 1 px tolerance keeps fractional
/// scroll positions from flickering the edge cues.
pub fn stack_overflow(scroll_top: f64, content_height: f64, viewport_height: f64) -> StackOverflow {
    const TOLERANCE: f64 = 1.0;
    let max_scroll = (content_height - viewport_height).max(0.0);
    if max_scroll <= TOLERANCE || !scroll_top.is_finite() {
        return StackOverflow::default();
    }
    let top = scroll_top.clamp(0.0, max_scroll);
    StackOverflow {
        above: top > TOLERANCE,
        below: top < max_scroll - TOLERANCE,
    }
}

/// Shipping `scrollStackBy`: move by whole card slots, clamped to content.
pub fn stack_scroll_target(
    scroll_top: f64,
    content_height: f64,
    viewport_height: f64,
    slots: i32,
) -> f64 {
    let max_scroll = (content_height - viewport_height).max(0.0);
    let top = if scroll_top.is_finite() {
        scroll_top
    } else {
        0.0
    };
    (top + f64::from(slots) * THUMBNAIL_CARD_SLOT).clamp(0.0, max_scroll)
}

/// Accessible name/tooltip for an overflow cue. Top-anchored stacks put the
/// newest capture first, so the upper cue reveals newer captures there.
pub fn overflow_cue_label(above: bool, top_anchor: bool) -> &'static str {
    if above != top_anchor {
        "Show older captures"
    } else {
        "Show newer captures"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_sizes_match_shipping_compact_units() {
        let kb = crate::file_size::FileSizeBase::NATIVE.factor();
        let mb = kb * kb;
        let gb = mb * kb;
        assert_eq!(format_file_size(kb - 1), format!("{} B", kb - 1));
        assert_eq!(format_file_size((kb * 12) / 10), "1.2 KB");
        assert_eq!(format_file_size((mb * 12) / 10), "1.2 MB");
        assert_eq!(format_file_size(125 * mb), "125 MB");
        assert_eq!(format_file_size(0), "0 B");
        assert_eq!(format_file_size(5_000 * gb), "5000 GB");
        // Just under a unit boundary moves up instead of reading "1000 KB" / "1024 KB".
        assert_eq!(
            format_file_size((kb - 1) * kb + (kb * 4) / 10),
            format!("{} KB", kb - 1)
        );
        assert_eq!(format_file_size((kb - 1) * kb + (kb * 6) / 10), "1 MB");
        // Whole values drop ".0", including ones that round to whole.
        assert_eq!(format_file_size(21 * kb), "21 KB");
        assert_eq!(format_file_size(20 * kb + (kb * 96) / 100), "21 KB");
        assert_eq!(format_file_size(21 * kb + (kb * 6) / 100), "21.1 KB");
        assert_eq!(format_file_size(10 * mb), "10 MB");
        assert_eq!(format_file_size(99 * kb + (kb * 96) / 100), "100 KB");
        assert_eq!(
            card_metadata(245_760),
            if cfg!(target_os = "windows") {
                "240 KB"
            } else {
                "246 KB"
            }
        );
    }

    #[test]
    fn overflow_cues_match_shipping_edges_tolerance_and_copy() {
        assert_eq!(stack_overflow(0.0, 500.0, 500.5), StackOverflow::default());
        assert_eq!(
            stack_overflow(0.0, 1_000.0, 600.0),
            StackOverflow {
                above: false,
                below: true
            }
        );
        assert_eq!(
            stack_overflow(400.0, 1_000.0, 600.0),
            StackOverflow {
                above: true,
                below: false
            }
        );
        assert_eq!(
            stack_overflow(0.5, 1_000.0, 600.0),
            StackOverflow {
                above: false,
                below: true
            }
        );
        assert_eq!(
            stack_overflow(200.0, 1_000.0, 600.0),
            StackOverflow {
                above: true,
                below: true
            }
        );
        assert_eq!(
            stack_overflow(f64::NAN, 1_000.0, 600.0),
            StackOverflow::default()
        );
        assert_eq!(stack_scroll_target(400.0, 1_000.0, 600.0, -1), 224.0);
        assert_eq!(stack_scroll_target(100.0, 1_000.0, 600.0, -1), 0.0);
        assert_eq!(stack_scroll_target(300.0, 1_000.0, 600.0, 1), 400.0);
        assert_eq!(stack_scroll_target(0.0, 500.0, 600.0, 1), 0.0);
        assert_eq!(overflow_cue_label(true, false), "Show older captures");
        assert_eq!(overflow_cue_label(false, false), "Show newer captures");
        assert_eq!(overflow_cue_label(true, true), "Show newer captures");
        assert_eq!(overflow_cue_label(false, true), "Show older captures");
    }

    #[test]
    fn outbound_file_drag_only_dismisses_on_accepted_external_copy() {
        use PreviewDragOutcome::{Dismiss, Reject, Retain};
        use PreviewDropLanding::{AppWindow, External, PreviewStack};
        assert_eq!(preview_drag_outcome(false, External), Retain);
        assert_eq!(preview_drag_outcome(false, PreviewStack), Reject);
        assert_eq!(preview_drag_outcome(false, AppWindow), Retain);
        assert_eq!(preview_drag_outcome(true, AppWindow), Retain);
        assert_eq!(preview_drag_outcome(true, PreviewStack), Reject);
        assert_eq!(preview_drag_outcome(true, External), Dismiss);
        assert_eq!(PREVIEW_DROP_REJECT_MS, 420);
    }

    #[test]
    fn a_failed_exit_restores_the_card_to_its_slot() {
        let mut stack = PreviewStack::default();
        for id in ["older", "middle", "latest"] {
            assert!(stack.insert(id.into()));
        }
        assert!(stack.remove("middle"));
        assert!(stack.restore("middle".into(), 1));
        assert_eq!(stack.ids(), &["older", "middle", "latest"]);
        assert!(
            !stack.restore("middle".into(), 0),
            "a present card stays put"
        );
        assert!(!stack.restore(String::new(), 0));
        assert!(stack.remove("latest"));
        assert!(
            stack.restore("latest".into(), 9),
            "the slot clamps to the end"
        );
        assert_eq!(stack.ids(), &["older", "middle", "latest"]);
    }

    #[test]
    fn stack_snapshot_clear_preserves_new_capture_and_empty_resets_parking() {
        let mut stack = PreviewStack::default();
        assert!(!stack.insert(String::new()));
        for id in ["older", "middle", "latest"] {
            assert!(stack.insert(id.into()));
        }
        assert!(!stack.insert("older".into()));
        stack.set_collapsed(true);
        let snapshot = stack.ids().to_vec();
        assert!(stack.insert("incoming".into()));
        assert!(stack.is_collapsed());
        assert!(stack.remove("middle"));
        assert!(!stack.remove("middle"));
        assert_eq!(stack.remove_all(&snapshot), 2);
        assert_eq!(stack.ids(), &["incoming"]);
        assert!(stack.is_collapsed());
        assert!(stack.remove("incoming"));
        assert!(!stack.is_collapsed());
        stack.set_collapsed(true);
        stack.insert("fresh".into());
        assert!(!stack.is_collapsed());
    }

    #[test]
    fn stack_layout_reverses_only_top_expansion_and_front_is_the_only_pile_target() {
        let mut stack = PreviewStack::default();
        assert_eq!(stack.content_height(), 0.);
        for id in ["A", "B", "C"] {
            stack.insert(id.into());
        }
        assert_eq!(stack.content_height(), 592.);
        assert_eq!(stack.card_layout(0, false).unwrap().y, 28.);
        assert_eq!(stack.card_layout(2, false).unwrap().y, 380.);
        assert_eq!(stack.card_layout(0, true).unwrap().y, 404.);
        assert_eq!(stack.card_layout(2, true).unwrap().y, 52.);
        assert!(stack.card_layout(0, true).unwrap().interactive);
        assert!(stack.card_layout(3, true).is_none());
        assert!(stack.card_layout(usize::MAX, false).is_none());
        stack.set_collapsed(true);
        // Independent shipping peek: 13 * 2 * (24 + .55 * 2) / (2 + 24).
        let peek = 25.1;
        // Frame reserves hover peeks, even though this pose uses idle peeks.
        let padding = 28. + 16. * 2. * 25.1 / 26.;
        assert!((stack.content_height() - (160. + 2. * padding)).abs() < 1e-9);
        assert!((stack.card_layout(0, false).unwrap().y - (padding - peek)).abs() < 1e-9);
        assert!((stack.card_layout(0, true).unwrap().y - (padding + peek)).abs() < 1e-9);
        assert!(!stack.card_layout(0, false).unwrap().interactive);
        assert_eq!(
            stack.card_layout(2, false).unwrap(),
            PreviewCardLayout {
                y: padding,
                depth: 0,
                interactive: true,
            }
        );
        for index in 3..40 {
            stack.insert(format!("capture-{index}"));
        }
        assert_eq!(stack.ids().len(), 40);
        assert_eq!(stack.card_layout(39, true).unwrap().depth, 0);
    }

    #[test]
    fn compact_depth_shade_preserves_front_and_caps_the_receding_tail() {
        assert_eq!(collapsed_dim_opacity(0), 0.);
        // Independently evaluate CSS min(.72, n * (24 + .55*n) / (n+24) * .14).
        assert!((collapsed_dim_opacity(1) - 0.13748).abs() < 1e-12);
        assert!((collapsed_dim_opacity(5) - 0.6456896551724138).abs() < 1e-12);
        assert_eq!(collapsed_dim_opacity(6), 0.72);
        assert_eq!(collapsed_dim_opacity(usize::MAX), 0.72);
    }

    #[test]
    fn collapsed_hover_fans_rear_cards_without_moving_front() {
        let mut stack = PreviewStack::default();
        for id in ["one", "two", "three", "four", "five", "six"] {
            assert!(stack.insert(id.into()));
        }
        stack.set_collapsed(true);
        for top_anchor in [false, true] {
            assert_eq!(
                stack.card_layout(5, top_anchor),
                stack.card_layout_hovered(5, top_anchor, true)
            );
            let rear = stack.card_layout(0, top_anchor).unwrap();
            let hovered = stack.card_layout_hovered(0, top_anchor, true).unwrap();
            // (16 - 13) * 5 * (24 + .55 * 5) / (24 + 5),
            // derived from the shipping pose rather than this implementation.
            let delta = if top_anchor {
                13.836206896551724
            } else {
                -13.836206896551724
            };
            assert!((hovered.y - rear.y - delta).abs() < 1e-9);
            assert!(hovered.y >= THUMBNAIL_PADDING);
            assert!(
                hovered.y + THUMBNAIL_CARD_HEIGHT <= stack.content_height() - THUMBNAIL_PADDING
            );
            assert!(!hovered.interactive);
        }
        stack.set_collapsed(false);
        for top_anchor in [false, true] {
            assert_eq!(
                stack.card_layout(0, top_anchor),
                stack.card_layout_hovered(0, top_anchor, true)
            );
        }
    }

    #[test]
    fn pile_spin_and_jitter_match_shipping_hashes() {
        // Reference values from thumbnailLayout.ts run under Node.
        for (id, expected) in [
            ("a", -2.967),
            ("capture-1", 2.854),
            ("2026-09-27T01-02-03-abc", -2.874),
            ("é😀", 2.781),
        ] {
            assert_eq!(stack_layer_rotation_deg(id, 1), expected, "{id}");
            assert_eq!(stack_layer_rotation_deg(id, 4), expected, "{id}");
            assert_eq!(stack_layer_rotation_deg(id, 0), 0.0);
        }
        for (depth, expected) in [
            (1, -0.177_334_425_598_382_97),
            (2, -0.031_316_160_764_545_2),
            (3, -0.036_153_761_976_808_31),
            (7, -0.013_686_959_248_788_108),
        ] {
            assert!(
                (stack_peek_jitter(depth) - expected).abs() < 1e-12,
                "{depth}"
            );
        }
        assert_eq!(stack_peek_jitter(0), 0.0);
        assert!(stack_peek_jitter(40).abs() < 1e-9);
    }

    #[test]
    fn pile_gravity_follows_the_dragged_position() {
        assert_eq!(
            stack_gravity_from_work_area(264.0, 0.0, 1000.0, 264.0, 0.0),
            -1.0
        );
        assert_eq!(
            stack_gravity_from_work_area(1000.0, 0.0, 1000.0, 264.0, 0.0),
            1.0
        );
        assert_eq!(
            stack_gravity_from_work_area(632.0, 0.0, 1000.0, 264.0, 0.0),
            0.0
        );
        assert_eq!(
            stack_gravity_from_work_area(5_000.0, 0.0, 1000.0, 264.0, 0.0),
            1.0
        );
        assert_eq!(
            stack_gravity_from_work_area(10.0, 0.0, 200.0, 264.0, 0.0),
            1.0
        );

        let monitor = bounds((0, 25, 1440, 875), (0, 0, 1440, 900), 1.0);
        use MiniPreviewPlacement::{BottomLeft, TopRight};
        assert_eq!(collapsed_stack_gravity(monitor, 3, None, BottomLeft), 1.0);
        assert_eq!(collapsed_stack_gravity(monitor, 3, None, TopRight), -1.0);
        let work = work_area(monitor);
        let middle = work.top
            + (work.height - work.bottom_gap) / 2.0
            + THUMBNAIL_COLLAPSED_TRAVEL_HEIGHT / 2.0;
        let dragged = ThumbnailStackOrigin {
            x: 400.0,
            edge: middle,
            anchor: ThumbnailStackAnchor::Bottom,
        };
        let gravity = collapsed_stack_gravity(monitor, 3, Some(dragged), BottomLeft);
        assert!(gravity.abs() < 0.01, "{gravity}");
        let low = ThumbnailStackOrigin {
            edge: 5_000.0,
            ..dragged
        };
        assert_eq!(
            collapsed_stack_gravity(monitor, 3, Some(low), BottomLeft),
            1.0
        );
    }

    #[test]
    fn moved_pile_switches_edges_with_shipping_hysteresis_without_jumping() {
        use MiniPreviewPlacement::{BottomLeft, BottomRight, TopLeft, TopRight};
        // Exactly 1000 points of horizontal/vertical travel, no auto-hide reserve.
        let monitor = bounds((0, 0, 1340, 1276), (0, 0, 1400, 1400), 1.0);
        for (current, x, y, expected) in [
            (BottomLeft, 600.01, 399.99, TopRight),
            (BottomLeft, 599.99, 400.01, BottomLeft),
            (TopRight, 399.99, 600.01, BottomLeft),
            (TopRight, 400.01, 599.99, TopRight),
            (TopLeft, 500.0, 500.0, TopLeft),
            (TopRight, 500.0, 500.0, TopRight),
            (BottomLeft, 500.0, 500.0, BottomLeft),
            (BottomRight, 500.0, 500.0, BottomRight),
        ] {
            let (origin, next) = move_collapsed_stack(monitor, 2, x, y, current);
            assert_eq!(next, expected);
            assert_eq!(origin.anchor.is_top(), expected.is_top());
            assert_eq!(origin.x, x);
            for count in [2, 3, 8] {
                let compact = thumbnail_geometry(monitor, count, true, Some(origin), next);
                assert!(
                    (compact.y + collapsed_padding(count) - (y + 52.0)).abs() < 1e-9,
                    "changing anchor/count must keep the front card pinned"
                );
            }
            let expanded = thumbnail_geometry(monitor, 2, false, Some(origin), next);
            let newest = card_layout_in(2, 1, false, next.is_top(), false).unwrap();
            assert_eq!(expanded.y + newest.y, y + 52.0);
        }
    }

    #[test]
    fn pile_pose_recedes_and_spins_only_near_the_middle() {
        let front = collapsed_card_pose("front", 0, false, 1.0, false);
        assert_eq!(
            (front.dx, front.dy, front.slot_dy, front.rotation_deg),
            (0.0, 0.0, 0.0, 0.0)
        );
        assert_eq!((front.scale_x, front.scale_y), (1.0, 1.0));

        for top in [false, true] {
            let mut previous = collapsed_card_pose("card", 0, false, 1.0, top);
            for depth in 1..6 {
                let gravity = if top { -1.0 } else { 1.0 };
                let pose = collapsed_card_pose("card", depth, false, gravity, top);
                // Corner piles keep square paper and recede in size and step.
                assert_eq!(pose.rotation_deg, 0.0);
                assert!(pose.scale_x < previous.scale_x && pose.scale_y <= pose.scale_x);
                let direction = if top { 1.0 } else { -1.0 };
                assert!(pose.dy * direction > previous.dy * direction, "{depth}");
                assert!(pose.dx < 0.0 && pose.dx > -8.0);
                previous = pose;
            }
        }
        let first = collapsed_card_pose("card", 1, false, 1.0, false);
        // translate + scale + perspective: a ~11 px lift at ~95% size.
        assert!((first.dy + 10.7).abs() < 0.2, "{first:?}");
        assert!((first.scale_x - 0.952).abs() < 0.002, "{first:?}");
        assert!((first.slot_dy - (first.dy + collapsed_peek(2, false))).abs() < 1e-9);

        let centred = collapsed_card_pose("capture-1", 1, false, 0.0, false);
        assert!((centred.rotation_deg - 2.854).abs() < 1e-9);
        assert!(centred.dy.abs() < 2.0, "gravity 0 gathers the peeks");
        assert!(centred.scale_x > first.scale_x, "proximity restores scale");
        let half = collapsed_card_pose("capture-1", 1, false, -0.5, false);
        assert!((half.rotation_deg - 1.427).abs() < 1e-9);

        let hover = collapsed_card_pose("card", 1, true, 1.0, false);
        assert!(hover.dy < first.dy, "the hover fan peeks further");
        assert!(hover.scale_x > first.scale_x);
        let nan = collapsed_card_pose("card", 1, false, f64::NAN, false);
        assert_eq!(nan, first);
    }

    /// Straight CSS: `translate3d rotateZ rotateX scale` about the anchored
    /// edge, then `perspective` about the front card centre (rest pose).
    fn css_project(
        depth: usize,
        spin_deg: f64,
        gravity: f64,
        top: bool,
        u: f64,
        v: f64,
    ) -> (f64, f64) {
        let pd = stack_pose_depth(depth as f64);
        let sign = if top { -1.0 } else { 1.0 };
        let proximity = 1.0 - gravity.abs();
        let tilt = (pd * -0.8 * sign).to_radians();
        let scale = 1.0 - pd * 0.025 + pd * proximity * 0.025;
        let spin = spin_deg.to_radians();
        let oy = sign * THUMBNAIL_CARD_HEIGHT / 2.0;
        let (x, y, z) = (scale * u, scale * (v - oy), 0.0);
        let (y, z) = (
            y * tilt.cos() - z * tilt.sin(),
            y * tilt.sin() + z * tilt.cos(),
        );
        let (x, y) = (
            x * spin.cos() - y * spin.sin(),
            x * spin.sin() + y * spin.cos(),
        );
        let ty = (pd * -13.0 + stack_peek_jitter(depth)) * gravity;
        let (x, y, z) = (x + pd * -0.8, y + oy + ty, z + pd * -24.0);
        let k = STACK_PERSPECTIVE_PX / (STACK_PERSPECTIVE_PX - z);
        (x * k, y * k)
    }

    #[test]
    fn drag_sway_leans_the_fanned_pose_like_the_shipping_transform() {
        // `.thumbnail-stack-drag-sway`: the hover transform plus the lean.
        let css = |id: &str, depth: usize, gravity: f64, (sx, sy): (f64, f64), u: f64, v: f64| {
            let pd = stack_pose_depth(depth as f64);
            let proximity = 1.0 - gravity.abs();
            let tilt = (pd * -0.7_f64).to_radians();
            let scale = 1.0 - pd * 0.02 + pd * proximity * 0.02;
            let spin =
                (stack_layer_rotation_deg(id, depth) * proximity + sx * pd * 0.12).to_radians();
            let oy = THUMBNAIL_CARD_HEIGHT / 2.0;
            let (x, y) = (scale * u, scale * (v - oy));
            let (y, z) = (y * tilt.cos(), y * tilt.sin());
            let (x, y) = (
                x * spin.cos() - y * spin.sin(),
                x * spin.sin() + y * spin.cos(),
            );
            let tx = pd * -0.6 + sx * pd * 0.7;
            let ty = (pd * -16.0 + stack_peek_jitter(depth) + sy * pd * 0.2) * gravity;
            let (x, y, z) = (x + tx, y + oy + ty, z + pd * -18.0);
            let k = STACK_PERSPECTIVE_PX / (STACK_PERSPECTIVE_PX - z);
            (x * k, y * k)
        };
        for (id, depth, gravity, sway) in [
            ("capture-1", 1, 1.0, (-3.0, 2.0)),
            ("card", 3, 0.4, (1.5, -2.0)),
        ] {
            let pose = collapsed_card_sway_pose(id, depth, gravity, false, sway);
            for (u, v) in [(0.0, 0.0), (-142.0, -80.0), (142.0, 80.0)] {
                let (x, y) = css(id, depth, gravity, sway, u, v);
                let (px, py) = project_card_point(&pose.projection, u, v);
                assert!((pose.dx + px - x).abs() < 1e-9, "{id} x {u},{v}");
                assert!((pose.dy + py - y).abs() < 1e-9, "{id} y {u},{v}");
            }
        }
        // No lean is exactly the fanned pose.
        assert_eq!(
            collapsed_card_sway_pose("card", 2, 1.0, false, (0.0, 0.0)),
            collapsed_card_pose("card", 2, true, 1.0, false)
        );
    }

    #[test]
    fn pile_projection_matches_the_css_3d_pose_with_its_keystone() {
        for (id, depth, gravity, top) in [
            ("capture-1", 1, 0.0, false),
            ("card", 3, 1.0, false),
            ("card", 5, -1.0, true),
            ("capture-1", 4, 0.4, false),
        ] {
            let pose = collapsed_card_pose(id, depth, false, gravity, top);
            let corners = [
                (0.0, 0.0),
                (-142.0, -80.0),
                (142.0, -80.0),
                (-142.0, 80.0),
                (60.0, 20.0),
            ];
            for (u, v) in corners {
                let (x, y) = css_project(depth, pose.rotation_deg, gravity, top, u, v);
                let (px, py) = project_card_point(&pose.projection, u, v);
                assert!((pose.dx + px - x).abs() < 1e-9, "{id} {depth} x {u},{v}");
                assert!((pose.dy + py - y).abs() < 1e-9, "{id} {depth} y {u},{v}");
            }
            // The edge away from the anchor tilts toward the viewer and draws wider.
            let far = if top { 80.0 } else { -80.0 };
            let width = |v: f64| {
                project_card_point(&pose.projection, 142.0, v).0
                    - project_card_point(&pose.projection, -142.0, v).0
            };
            if pose.rotation_deg == 0.0 {
                assert!(width(far) > width(-far) + 0.1, "{id} {depth}");
            }
        }
        let front = collapsed_card_pose("front", 0, true, 1.0, false);
        assert_eq!(front.projection, IDENTITY_PROJECTION);
        assert_eq!(
            project_card_point(&front.projection, 3.0, -4.0),
            (3.0, -4.0)
        );
    }

    #[test]
    fn rear_media_blur_follows_the_pose_depth() {
        assert_eq!(collapsed_media_blur(0, false), 0.0);
        assert_eq!(collapsed_media_blur(0, true), 0.0);
        let pose = stack_pose_depth(2.0);
        assert!((collapsed_media_blur(2, false) - pose * 1.15).abs() < 1e-12);
        assert!((collapsed_media_blur(2, true) - pose * 0.75).abs() < 1e-12);
    }

    fn bounds(
        work: (i32, i32, u32, u32),
        full: (i32, i32, u32, u32),
        scale_factor: f64,
    ) -> ThumbnailMonitorBounds {
        ThumbnailMonitorBounds {
            work_x: work.0,
            work_y: work.1,
            work_width: work.2,
            work_height: work.3,
            full_x: full.0,
            full_y: full.1,
            full_width: full.2,
            full_height: full.3,
            scale_factor,
        }
    }

    fn stack_geometry(
        bounds: ThumbnailMonitorBounds,
        count: usize,
        collapsed: bool,
        origin: Option<ThumbnailStackOrigin>,
    ) -> ThumbnailWindowGeometry {
        thumbnail_geometry(
            bounds,
            count,
            collapsed,
            origin,
            MiniPreviewPlacement::BottomLeft,
        )
    }

    fn stack_xyh(
        bounds: ThumbnailMonitorBounds,
        count: usize,
        collapsed: bool,
        origin: Option<ThumbnailStackOrigin>,
    ) -> (f64, f64, f64) {
        let geometry = stack_geometry(bounds, count, collapsed, origin);
        (geometry.x, geometry.y, geometry.height)
    }

    #[test]
    fn blocks_overlapping_capture_preparation() {
        let mut visibility = ThumbnailVisibility::default();

        let first = visibility
            .begin_capture()
            .expect("first capture should start");
        assert!(visibility.begin_capture().is_none());
        assert!(visibility.is_suppressed());

        assert!(visibility.restore_capture(first));
        assert!(!visibility.is_suppressed());
        assert!(visibility.begin_capture().is_some());
    }

    #[test]
    fn ignores_stale_restore_and_image_ready_events_after_the_next_capture_starts() {
        let mut visibility = ThumbnailVisibility::default();

        let first = visibility
            .begin_capture()
            .expect("first capture should start");
        assert!(visibility.wait_for_artifact(first, "first".to_owned()));
        let second = visibility
            .begin_capture()
            .expect("second capture should start");

        assert!(!visibility.restore_capture(first));
        assert!(visibility.is_suppressed());
        assert!(visibility.wait_for_artifact(second, "second".to_owned()));

        assert!(!visibility.mark_artifact_ready("first"));
        assert!(visibility.is_suppressed());
        assert!(visibility.mark_artifact_ready("second"));
        assert!(!visibility.is_suppressed());
    }

    #[test]
    fn only_the_current_artifact_counts_as_waiting() {
        let mut visibility = ThumbnailVisibility::default();

        let first = visibility
            .begin_capture()
            .expect("first capture should start");
        assert!(!visibility.is_waiting_for_artifact("first"));
        assert!(visibility.wait_for_artifact(first, "first".to_owned()));
        assert!(visibility.is_waiting_for_artifact("first"));

        let second = visibility
            .begin_capture()
            .expect("second capture should start");
        assert!(!visibility.is_waiting_for_artifact("first"));
        assert!(visibility.wait_for_artifact(second, "second".to_owned()));
        assert!(visibility.mark_artifact_ready("second"));
        assert!(!visibility.is_waiting_for_artifact("second"));
    }

    #[test]
    fn disabling_previews_releases_only_an_artifact_wait() {
        let mut visibility = ThumbnailVisibility::default();

        let capture = visibility.begin_capture().expect("capture should start");
        assert!(!visibility.stop_waiting_for_artifact());
        assert!(visibility.is_suppressed());

        assert!(visibility.wait_for_artifact(capture, "artifact".to_owned()));
        assert!(visibility.stop_waiting_for_artifact());
        assert!(!visibility.is_suppressed());
    }

    #[test]
    fn capture_ui_suppression_stays_active_across_a_screenshot_preview() {
        let mut visibility = ThumbnailVisibility::default();
        visibility.suppress_for_capture_ui();

        let capture = visibility.begin_capture().expect("capture should start");
        assert!(visibility.wait_for_artifact(capture, "artifact".to_owned()));
        assert!(visibility.mark_artifact_ready("artifact"));
        assert!(visibility.is_suppressed());

        visibility.restore_capture_ui();
        assert!(!visibility.is_suppressed());
    }

    #[test]
    fn stack_origin_survives_expand_and_clears_with_session_placement() {
        let mut visibility = ThumbnailVisibility::default();
        visibility.set_stack_origin(ThumbnailStackOrigin {
            x: 120.0,
            edge: 640.0,
            anchor: ThumbnailStackAnchor::Bottom,
        });
        visibility.collapse();
        visibility.expand();
        assert!(!visibility.is_collapsed());
        assert_eq!(visibility.stack_origin().unwrap().x, 120.0);
        assert_eq!(visibility.stack_origin().unwrap().edge, 640.0);
        assert_eq!(
            visibility.stack_origin().unwrap().anchor,
            ThumbnailStackAnchor::Bottom
        );

        visibility.reset_session_placement();
        assert!(visibility.stack_origin().is_none());
        assert!(!visibility.is_collapsed());
    }

    #[test]
    fn a_new_preview_keeps_the_stack_collapsed() {
        let mut visibility = ThumbnailVisibility::default();
        visibility.collapse();
        assert!(visibility.is_collapsed());

        visibility.expand();
        assert!(!visibility.is_collapsed());

        visibility.collapse();
        let capture = visibility.begin_capture().expect("capture should start");
        assert!(visibility.is_collapsed());
        assert!(visibility.wait_for_artifact(capture, "artifact".to_owned()));
        assert!(visibility.mark_artifact_ready("artifact"));
        assert!(visibility.is_collapsed());
    }

    #[test]
    fn cancelling_a_capture_keeps_the_stack_collapsed() {
        let mut visibility = ThumbnailVisibility::default();
        visibility.collapse();
        let capture = visibility.begin_capture().expect("capture should start");
        assert!(visibility.restore_capture(capture));
        assert!(visibility.is_collapsed());
        assert!(!visibility.is_suppressed());
    }

    #[test]
    fn stacks_thumbnails_upward_in_logical_pixels_on_retina_displays() {
        assert_eq!(
            stack_xyh(
                bounds((0, 0, 3_992, 2_048), (0, 0, 3_992, 2_160), 2.0),
                1,
                false,
                None,
            ),
            (0.0, 772.0, 240.0)
        );
        assert_eq!(
            stack_xyh(
                bounds((-3_840, 0, 3_840, 2_048), (-3_840, 0, 3_840, 2_160), 2.0),
                2,
                false,
                None,
            ),
            (-1_920.0, 596.0, 416.0)
        );
        assert_eq!(
            stack_xyh(
                bounds((0, 0, 3_992, 2_048), (0, 0, 3_992, 2_160), 2.0),
                1,
                true,
                None,
            ),
            (0.0, 748.0, 264.0)
        );
    }

    #[test]
    fn keeps_the_thumbnail_stack_inside_the_monitor_work_area() {
        let (_, top, height) = stack_xyh(
            bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0),
            1,
            false,
            None,
        );

        assert_eq!(top + height, 1_040.0 - THUMBNAIL_SYSTEM_CHROME_GAP);
        assert!(top + height < 1_040.0);
    }

    #[test]
    fn reserves_space_when_work_area_matches_full_monitor_auto_hide() {
        let (_, top, height) = stack_xyh(
            bounds((0, 0, 1_920, 1_080), (0, 0, 1_920, 1_080), 1.0),
            1,
            false,
            None,
        );

        let window_bottom = top + height;
        assert!(window_bottom <= 1_080.0 - THUMBNAIL_AUTO_HIDE_RESERVE);
        assert_eq!(
            window_bottom,
            1_080.0 - THUMBNAIL_AUTO_HIDE_RESERVE - THUMBNAIL_SYSTEM_CHROME_GAP
        );
    }

    #[test]
    fn reserves_bottom_space_when_top_system_chrome_remains_visible() {
        let (_, top, height) = stack_xyh(
            bounds((0, 48, 3_992, 2_112), (0, 0, 3_992, 2_160), 2.0),
            1,
            false,
            None,
        );

        assert_eq!(
            top + height,
            1_080.0 - THUMBNAIL_AUTO_HIDE_RESERVE - THUMBNAIL_SYSTEM_CHROME_GAP
        );
    }

    #[test]
    fn places_a_dragged_stack_at_the_stored_origin() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        let (x, y, height) = stack_xyh(
            work,
            1,
            true,
            Some(ThumbnailStackOrigin {
                x: 420.0,
                edge: 520.0,
                anchor: ThumbnailStackAnchor::Bottom,
            }),
        );
        assert_eq!(height, 264.0);
        assert_eq!((x, y), (420.0, 256.0));
        assert_eq!(y + 52.0 + 160.0 + 52.0, 520.0);
    }

    #[test]
    fn keeps_a_dragged_collapsed_pile_on_its_origin_after_another_capture() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        let origin = ThumbnailStackOrigin {
            x: 420.0,
            edge: 640.0,
            anchor: ThumbnailStackAnchor::Bottom,
        };
        let three = stack_geometry(work, 3, true, Some(origin));
        let four = stack_geometry(work, 4, true, Some(origin));
        assert_eq!(three.x, 420.0);
        assert_eq!(four.x, 420.0);
        let three_padding = collapsed_padding(3);
        let four_padding = collapsed_padding(4);
        assert_eq!(three.y + three_padding + 160.0 + 52.0, 640.0);
        assert_eq!(four.y + four_padding + 160.0 + 52.0, 640.0);

        let expanded = stack_geometry(work, 4, false, Some(origin));
        assert_eq!(expanded.y, 0.0);
        assert!(expanded.height > four.height);
        let retained_y = window_top(
            four.y,
            expanded.height,
            four.height,
            ThumbnailStackAnchor::Bottom,
        );
        assert!((retained_y + expanded.height - four_padding - 160.0 - 428.0).abs() < 1e-9);
    }

    #[test]
    fn restores_a_top_aligned_pile_without_consuming_preserved_slack() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        let geometry = thumbnail_geometry(
            work,
            1,
            true,
            Some(ThumbnailStackOrigin {
                x: 420.0,
                edge: 0.0,
                anchor: ThumbnailStackAnchor::Top,
            }),
            MiniPreviewPlacement::BottomLeft,
        );
        assert_eq!(geometry.height, 264.0);
        assert_eq!((geometry.x, geometry.y), (420.0, 0.0));
        assert_eq!(geometry.anchor, ThumbnailStackAnchor::Bottom);
        let retained_y = window_top(geometry.y, 792.0, geometry.height, geometry.anchor);
        assert_eq!(retained_y, -528.0);
        assert_eq!(retained_y + 792.0 - 52.0 - 160.0, 52.0);
    }

    #[test]
    fn collapsed_physical_frame_is_independent_of_expansion_anchor() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        let front_y = 420.0;
        let top = stack_geometry(
            work,
            6,
            true,
            Some(ThumbnailStackOrigin {
                x: 300.0,
                edge: front_y - 52.0,
                anchor: ThumbnailStackAnchor::Top,
            }),
        );
        let bottom = stack_geometry(
            work,
            6,
            true,
            Some(ThumbnailStackOrigin {
                x: 300.0,
                edge: front_y + 160.0 + 52.0,
                anchor: ThumbnailStackAnchor::Bottom,
            }),
        );
        assert_eq!(top, bottom);
        assert_eq!(top.anchor, ThumbnailStackAnchor::Bottom);
        assert_eq!(top.y + collapsed_padding(6), front_y);
    }

    #[test]
    fn collapsed_frame_preserves_tall_window_and_origin_round_trip() {
        let count = 100;
        let padding = collapsed_padding(count);
        let desired_height = collapsed_frame_height(count);
        assert_eq!(desired_height, 160.0 + 2.0 * padding);
        assert!(desired_height > 264.0);

        let retained_height = 1_400.0;
        let actual_y = -300.0;
        let front_y = actual_y + retained_height - padding - 160.0;
        for anchor in [ThumbnailStackAnchor::Top, ThumbnailStackAnchor::Bottom] {
            let virtual_y = collapsed_virtual_y(front_y, retained_height, anchor);
            assert_eq!(
                collapsed_front_y(virtual_y, retained_height, anchor),
                front_y
            );
            let edge = if anchor.is_top() {
                front_y - 52.0
            } else {
                front_y + 160.0 + 52.0
            };
            let recovered_front = if anchor.is_top() {
                edge + 52.0
            } else {
                edge - 160.0 - 52.0
            };
            assert_eq!(recovered_front, front_y);
        }
    }

    #[test]
    fn clamps_a_dragged_stack_to_the_work_area() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        assert_eq!(
            stack_xyh(
                work,
                1,
                true,
                Some(ThumbnailStackOrigin {
                    x: 8_000.0,
                    edge: 8_000.0,
                    anchor: ThumbnailStackAnchor::Bottom,
                }),
            ),
            (1_580.0, 764.0, 264.0)
        );
        assert_eq!(
            clamp_aligned_frame(
                -40.0,
                -20.0,
                240.0,
                240.0,
                work_area(work),
                ThumbnailStackAnchor::Bottom,
            ),
            (0.0, 0.0)
        );
    }

    #[test]
    fn lets_a_collapsed_pile_reach_the_top_when_the_window_stays_tall() {
        let work = work_area(bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0));
        assert_eq!(
            clamp_aligned_frame(
                -40.0,
                -800.0,
                792.0,
                240.0,
                work,
                ThumbnailStackAnchor::Bottom
            ),
            (0.0, -552.0)
        );
        assert_eq!(
            clamp_aligned_frame(
                420.0,
                400.0,
                792.0,
                240.0,
                work,
                ThumbnailStackAnchor::Bottom
            ),
            (420.0, 236.0)
        );
        assert_eq!(-552.0 + 792.0 - 240.0, 0.0);
        assert_eq!(
            clamp_aligned_frame(-40.0, -800.0, 792.0, 240.0, work, ThumbnailStackAnchor::Top),
            (0.0, 0.0)
        );
        assert_eq!(
            clamp_aligned_frame(
                420.0,
                2_000.0,
                792.0,
                240.0,
                work,
                ThumbnailStackAnchor::Top
            ),
            (420.0, 788.0)
        );
        assert_eq!(788.0 + 240.0, 1_040.0 - THUMBNAIL_SYSTEM_CHROME_GAP);
    }

    #[test]
    fn moves_a_collapsed_pile_through_a_retained_on_screen_frame() {
        let work = work_area(bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0));
        let frame_height = 792.0;
        let padding = 52.0;

        let top = collapsed_window_position(-40.0, -800.0, frame_height, padding, work);
        assert_eq!(top.x, 0.0);
        assert_eq!(top.frame_y, 0.0);
        assert_eq!(top.front_y, 52.0);
        assert_eq!(top.content_y, 52.0);

        let middle = collapsed_window_position(420.0, 400.0, frame_height, padding, work);
        assert_eq!(middle.frame_y, 0.0);
        assert_eq!(middle.front_y, 400.0);
        assert_eq!(middle.content_y, 400.0);

        let bottom = collapsed_window_position(8_000.0, 8_000.0, frame_height, padding, work);
        assert_eq!(bottom.x, 1_580.0);
        assert_eq!(bottom.frame_y, 236.0);
        assert_eq!(bottom.front_y, 816.0);
        assert_eq!(bottom.content_y, 580.0);
        assert_eq!(bottom.frame_y + frame_height, 1_028.0);
    }

    #[test]
    fn collapsed_content_position_is_continuous_when_the_frame_reaches_an_edge() {
        let work = work_area(bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0));
        let before = collapsed_window_position(100.0, 579.0, 792.0, 52.0, work);
        let edge = collapsed_window_position(100.0, 580.0, 792.0, 52.0, work);
        let after = collapsed_window_position(100.0, 581.0, 792.0, 52.0, work);

        assert_eq!(before.front_y + 1.0, edge.front_y);
        assert_eq!(edge.front_y + 1.0, after.front_y);
        assert_eq!(before.frame_y, 0.0);
        assert_eq!(edge.frame_y, 0.0);
        assert_eq!(after.frame_y, 1.0);
        assert_eq!(before.content_y + 1.0, edge.content_y);
        assert_eq!(edge.content_y, after.content_y);
    }

    #[test]
    fn places_the_stack_in_the_chosen_screen_corner() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        let top_right = thumbnail_geometry(work, 1, false, None, MiniPreviewPlacement::TopRight);
        assert_eq!(top_right.x, 1_580.0);
        assert_eq!(top_right.y, THUMBNAIL_SYSTEM_CHROME_GAP);
        assert_eq!(top_right.height, 240.0);
        assert_eq!(top_right.anchor, ThumbnailStackAnchor::Top);

        let bottom_right =
            thumbnail_geometry(work, 1, false, None, MiniPreviewPlacement::BottomRight);
        assert_eq!(bottom_right.x, 1_580.0);
        assert_eq!(
            bottom_right.y + bottom_right.height,
            1_040.0 - THUMBNAIL_SYSTEM_CHROME_GAP
        );
        assert_eq!(bottom_right.anchor, ThumbnailStackAnchor::Bottom);
    }

    #[test]
    fn expands_a_top_anchored_pile_downward() {
        let work = bounds((0, 0, 1_920, 1_040), (0, 0, 1_920, 1_080), 1.0);
        let collapsed = thumbnail_geometry(
            work,
            3,
            true,
            Some(ThumbnailStackOrigin {
                x: 80.0,
                edge: 24.0,
                anchor: ThumbnailStackAnchor::Top,
            }),
            MiniPreviewPlacement::BottomLeft,
        );
        let expanded = thumbnail_geometry(
            work,
            3,
            false,
            Some(ThumbnailStackOrigin {
                x: 80.0,
                edge: 24.0,
                anchor: ThumbnailStackAnchor::Top,
            }),
            MiniPreviewPlacement::BottomLeft,
        );
        assert!((collapsed.y - (76.0 - collapsed_padding(3))).abs() < 1e-9);
        assert_eq!(collapsed.anchor, ThumbnailStackAnchor::Bottom);
        assert_eq!(expanded.y, 24.0);
        assert!(expanded.height > collapsed.height);
        assert_eq!(expanded.anchor, ThumbnailStackAnchor::Top);
        assert_eq!(
            window_top(24.0, 792.0, 240.0, ThumbnailStackAnchor::Top),
            24.0
        );
        assert_eq!(
            window_top(24.0, 792.0, 240.0, ThumbnailStackAnchor::Bottom),
            24.0 - (792.0 - 240.0)
        );
    }

    #[test]
    fn keeps_visible_thumbnail_window_from_shrinking_after_dismiss() {
        assert_eq!(visible_window_height(400.0, Some(584.0), true), 584.0);
        assert_eq!(visible_window_height(584.0, Some(400.0), true), 584.0);
        assert_eq!(visible_window_height(216.0, None, true), 216.0);
    }

    #[test]
    fn hides_mini_previews_when_the_preference_is_disabled() {
        assert!(stack_should_be_visible(1, false, true, false));
        assert!(!stack_should_be_visible(1, true, true, false));
        assert!(!stack_should_be_visible(1, false, false, false));
        assert!(!stack_should_be_visible(0, false, true, false));
    }

    #[test]
    fn keeps_mini_previews_visible_during_capture_when_included() {
        assert!(stack_should_be_visible(1, true, true, true));
        assert!(!stack_should_be_visible(1, true, false, true));
        assert!(!stack_should_be_visible(0, true, true, true));
    }

    #[test]
    fn keeps_the_minimized_stack_visible() {
        assert!(stack_should_be_visible(2, false, true, false));
    }

    #[test]
    fn collapsed_stack_window_fits_the_receding_pile() {
        assert_eq!(collapsed_frame_height(1), 264.0);
        assert_eq!(stack_height(1), 240.0);
        assert!(collapsed_frame_height(8) > collapsed_frame_height(4));
        assert!(collapsed_frame_height(8) < stack_height(8));
        let pose_3 = 3.0 * (24.0 + 0.55 * 3.0) / (3.0 + 24.0);
        let peek = pose_3 * 16.0;
        assert!((collapsed_frame_height(4) - (160.0 + 2.0 * (peek + 28.0))).abs() < 1e-9);
    }

    #[test]
    fn shrinks_non_macos_thumbnail_windows_to_avoid_invisible_click_blockers() {
        assert_eq!(visible_window_height(400.0, Some(584.0), false), 400.0);
    }

    #[test]
    fn collapsed_hit_target_extents_cover_peeking_cards_in_both_states() {
        assert_eq!(
            collapsed_hit_target_extents(0, false, 1.0, false),
            (0.0, 0.0)
        );
        assert_eq!(
            collapsed_hit_target_extents(1, true, 1.0, false),
            (0.0, 0.0)
        );

        // Bottom-anchored: extends upward only, grows when fanned, stays within frame padding.
        let (rest_up, rest_down) = collapsed_hit_target_extents(6, false, 1.0, false);
        let (fan_up, fan_down) = collapsed_hit_target_extents(6, true, 1.0, false);
        assert_eq!(rest_down, 0.0);
        assert_eq!(fan_down, 0.0);
        assert!(rest_up > 20.0 && fan_up > rest_up);
        assert!(fan_up < collapsed_padding(6));

        // Top-anchored: mirrors downward.
        let (top_rest_up, top_rest_down) = collapsed_hit_target_extents(6, false, -1.0, true);
        let (top_fan_up, top_fan_down) = collapsed_hit_target_extents(6, true, -1.0, true);
        assert_eq!(top_rest_up, 0.0);
        assert_eq!(top_fan_up, 0.0);
        assert!((top_rest_down - rest_up).abs() < 1e-9);
        assert!((top_fan_down - fan_up).abs() < 1e-9);

        // Encloses the actual projected top edge of the deepest card at rest and fanned.
        let half_h = THUMBNAIL_CARD_HEIGHT / 2.0;
        let pose = collapsed_card_pose("oldest", 5, true, 1.0, false);
        let (_, py) = project_card_point(&pose.projection, 0.0, -half_h);
        let top_reach = -half_h - (pose.dy + py);
        assert!(fan_up >= top_reach - 1e-9);

        // Non-finite gravity falls back to bottom (+1).
        assert_eq!(
            collapsed_hit_target_extents(4, false, f64::NAN, false),
            collapsed_hit_target_extents(4, false, 1.0, false)
        );
    }
}
