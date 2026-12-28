//! Preview-stack motion both native hosts share: card exits (the Close streak
//! and the dust delete), survivors settling into the hole, the Clear all
//! stagger, the stack toolbar's entrances and exits, and dust particles.
//!
//! Ported from `apps/desktop/ui/src/lib/thumbnailLayout.ts`,
//! `lib/thumbnailExit.ts`, the `ThumbnailCard` exit flow in `App.tsx` and
//! `styles/mini-preview.css`. Timings and curves live in [`crate::motion`];
//! this module owns the rules and geometry so AppKit and wgpu cannot drift.
//! Hosts own drawing and clocks: every function takes elapsed milliseconds
//! on any monotonic clock.

use serde::Serialize;

use crate::motion::{CubicBezier, Motion, MotionTokens, Pose, Transition, Tween};
use crate::preview::THUMBNAIL_CARD_SLOT;

/// `THUMBNAIL_DISMISS_STACK_MOTION_DELAY_MS`: survivors start sliding once the
/// Close streak has left the card.
pub const DISMISS_SETTLE_DELAY_MS: f64 = 450.0;
/// `THUMBNAIL_DELETE_STACK_MOTION_DELAY_MS`: survivors wait for the ash phase.
pub const DELETE_SETTLE_DELAY_MS: f64 = 1_800.0;
/// `thumbnail-delete 2.9s`: a dust delete holds its slot this long.
pub const DUST_HOLD_MS: f64 = 2_900.0;
/// `THUMBNAIL_CLEAR_STAGGER_MS` / `_MAX_MS`: Clear all starts the bottom card
/// first and each card above it 36 ms later, capped at 180 ms.
pub const CLEAR_STAGGER_MS: f64 = 36.0;
pub const CLEAR_STAGGER_MAX_MS: f64 = 180.0;
/// Expand's label reveal ([`crate::motion::Motion::PreviewLabelsReveal`]),
/// from the pile's front card back.
pub const LABEL_REVEAL_STAGGER_MS: f64 = 45.0;
pub const LABEL_REVEAL_STAGGER_MAX_MS: f64 = 180.0;
/// `THUMBNAIL_DISSOLVE_WAVE_MS`: the ash front travels from the trash control
/// to the farthest corner in this long.
pub const DISSOLVE_WAVE_MS: f64 = 720.0;
/// `thumbnail-dust-clip 2.55s`: the dust layer's clip opens, then it fades.
pub const DUST_CLIP_MS: f64 = 2_550.0;
/// `--dust-pad`: dust may fly this far outside the card.
pub const DUST_LAYER_PAD: f64 = 120.0;
/// `THUMBNAIL_DUST_TARGET_CELL_PX` and `THUMBNAIL_DUST_MAX_PARTICLES`.
pub const DUST_TARGET_CELL: f64 = 11.0;
pub const DUST_MAX_PARTICLES: usize = 220;
/// Delete control centres (`THUMBNAIL_DELETE_ORIGIN_*`): the first control
/// before a folder save, beside Close after one.
pub const DELETE_ORIGIN_FIRST_X: f64 = 22.5;
pub const DELETE_ORIGIN_AFTER_CLOSE_X: f64 = 57.5;
pub const DELETE_ORIGIN_Y: f64 = 22.5;

/// How a card leaves the stack.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitKind {
    /// Close, Clear all and an unsaved Delete's dismissal:
    /// [`Motion::PreviewDismiss`] with the [`Motion::PreviewDismissStreak`]
    /// on the media.
    Dismiss,
    /// Delete: the card dissolves into dust from the trash control.
    Dust,
    /// Delete when dust cannot be built: [`Motion::PreviewDeleteFallback`].
    DeleteFallback,
}

impl ExitKind {
    /// How long the card keeps its slot (its exit animation's duration).
    pub fn hold_ms(self) -> f64 {
        match self {
            Self::Dismiss => 1_030.0,
            Self::Dust => DUST_HOLD_MS,
            Self::DeleteFallback => 680.0,
        }
    }

    /// When survivors begin sliding into the slot. The fallback collapses its
    /// slot from its 55 % keyframe, so survivors follow from there.
    pub fn settle_delay_ms(self) -> f64 {
        match self {
            Self::Dismiss => DISMISS_SETTLE_DELAY_MS,
            Self::Dust => DELETE_SETTLE_DELAY_MS,
            Self::DeleteFallback => 0.55 * 680.0,
        }
    }

    /// The card's own keyframes; dust is drawn from [`DustParticle`]s.
    pub fn motion(self) -> Option<Motion> {
        match self {
            Self::Dismiss => Some(Motion::PreviewDismiss),
            Self::Dust => None,
            Self::DeleteFallback => Some(Motion::PreviewDeleteFallback),
        }
    }
}

/// The survivor settle ([`Transition::PreviewStackSettle`]). Shipping writes
/// its timing literally, so it resolves without a token table.
pub fn settle_tween() -> Tween {
    Tween {
        duration_ms: 580.0,
        easing: CubicBezier {
            x1: 0.4,
            y1: 0.0,
            x2: 0.2,
            y2: 1.0,
        },
    }
}

/// Clear all's start delay for chronological `index` of `count` live cards:
/// the bottom card leaves first.
pub fn clear_delay_ms(count: usize, index: usize, top_anchor: bool) -> f64 {
    let from_bottom = if top_anchor {
        index
    } else {
        count.saturating_sub(index + 1)
    };
    (from_bottom as f64 * CLEAR_STAGGER_MS).min(CLEAR_STAGGER_MAX_MS)
}

/// When a card that landed from the expanding pile at `depth` (0 is the
/// front card) starts easing its labels back in.
pub fn label_reveal_delay_ms(depth: usize) -> f64 {
    (depth as f64 * LABEL_REVEAL_STAGGER_MS).min(LABEL_REVEAL_STAGGER_MAX_MS)
}

/// One card leaving the stack while it keeps its slot.
#[derive(Clone, Debug, PartialEq)]
pub struct CardExit {
    pub kind: ExitKind,
    /// When the exit was requested.
    pub started_ms: f64,
    /// Clear all's stagger; the exit's animation starts this much later.
    pub delay_ms: f64,
    /// Whether older cards slide into the slot (not while Clear all empties
    /// the whole stack).
    pub settles: bool,
    /// Slots this card had already moved when it began exiting. An exiting
    /// card keeps its screen position instead of sliding into later holes;
    /// removing a later slot rebases this value, possibly below zero.
    pub frozen_shift: f64,
}

impl CardExit {
    /// Milliseconds into the exit's own animation.
    pub fn elapsed_ms(&self, now_ms: f64) -> f64 {
        now_ms - self.started_ms - self.delay_ms
    }

    pub fn finished(&self, now_ms: f64, reduced_motion: bool) -> bool {
        reduced_motion || self.elapsed_ms(now_ms) >= self.kind.hold_ms()
    }
}

/// Cards in display order, live and exiting, oldest first. Hosts lay out and
/// size the stack from [`Self::display_ids`] so an exiting card holds its slot
/// (shipping keeps `flex-basis: 160px` through every exit), slide live cards
/// by [`Self::shift_px`], and drop finished exits with [`Self::prune`], after
/// which the ordinary layout for the smaller stack lands where the slide
/// ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StackExits {
    display: Vec<String>,
    exits: Vec<(String, CardExit)>,
    shifts: Vec<(String, SlotShift)>,
}

/// A survivor's current presentation and its accumulated destination. A new
/// exit holds that presentation until its own settle delay, including at zero.
#[derive(Clone, Debug, PartialEq)]
struct SlotShift {
    from: f64,
    to: f64,
    start_ms: f64,
}

impl SlotShift {
    fn value(&self, now_ms: f64, reduced: bool, settle: &Tween) -> f64 {
        if now_ms < self.start_ms && !reduced {
            self.from
        } else {
            settle.value(self.from, self.to, now_ms - self.start_ms, reduced)
        }
    }
}

impl StackExits {
    /// Follow the stack's live membership (oldest first). Exiting cards keep
    /// their places; live cards follow `live`'s order (preserving reorders and
    /// mid-stack restores).
    pub fn sync(&mut self, live: &[String]) {
        if self.exits.is_empty() {
            self.display = live.to_vec();
            self.shifts.retain(|(id, _)| self.display.contains(id));
            return;
        }
        let old = std::mem::take(&mut self.display);
        let new_live: Vec<&String> = live
            .iter()
            .filter(|id| !old.contains(id) || self.exiting(id).is_some())
            .collect();
        let mut display = live.to_vec();
        for (index, id) in old.iter().enumerate().rev() {
            if self.exiting(id).is_none() || display.contains(id) {
                continue;
            }
            let successor = old[index + 1..]
                .iter()
                .find(|after| display.contains(after) && !new_live.contains(after));
            let insertion = successor
                .and_then(|after| display.iter().position(|existing| existing == after))
                .or_else(|| {
                    display
                        .iter()
                        .position(|existing| new_live.contains(&existing))
                })
                .unwrap_or(display.len());
            display.insert(insertion, id.clone());
        }
        self.display = display;
        self.shifts.retain(|(id, _)| self.display.contains(id));
    }

    /// Start `id`'s exit. `live` is the stack's membership that still includes
    /// `id`; remove it from the stack afterwards. Returns false for a card that
    /// is unknown or already leaving.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        live: &[String],
        id: &str,
        kind: ExitKind,
        now_ms: f64,
        delay_ms: f64,
        settles: bool,
        settle: &Tween,
    ) -> bool {
        self.sync(live);
        if !self.display.iter().any(|existing| existing == id) || self.exiting(id).is_some() {
            return false;
        }
        let frozen_shift = self.shift_slots(id, now_ms, false, settle);
        let index = self
            .display
            .iter()
            .position(|existing| existing == id)
            .unwrap();
        let survivors: Vec<_> = self.display[..index]
            .iter()
            .filter(|older| self.exiting(older).is_none())
            .map(|older| {
                (
                    older.clone(),
                    self.shift_slots(older, now_ms, false, settle),
                )
            })
            .collect();
        self.exits.push((
            id.to_owned(),
            CardExit {
                kind,
                started_ms: now_ms,
                delay_ms: delay_ms.max(0.0),
                settles,
                frozen_shift,
            },
        ));
        self.shifts.retain(|(existing, _)| existing != id);
        if settles {
            for (older, from) in survivors {
                let to = self.target_slots(&older);
                let ready = now_ms + delay_ms.max(0.0) + kind.settle_delay_ms();
                let start_ms = self
                    .shifts
                    .iter()
                    .find(|(existing, _)| existing == &older)
                    .map_or(ready, |(_, shift)| ready.max(shift.start_ms));
                self.shifts.retain(|(existing, _)| existing != &older);
                self.shifts.push((older, SlotShift { from, to, start_ms }));
            }
        }
        true
    }

    pub fn exiting(&self, id: &str) -> Option<&CardExit> {
        self.exits
            .iter()
            .find_map(|(exit, state)| (exit == id).then_some(state))
    }

    pub fn is_empty(&self) -> bool {
        self.exits.is_empty()
    }

    pub fn display_ids(&self) -> &[String] {
        &self.display
    }

    /// Number of cards that currently occupy slots.
    pub fn display_count(&self) -> usize {
        self.display.len()
    }

    /// Drop finished exits once shrinking the stack cannot clip a remaining
    /// card. Returns whether any card left.
    pub fn prune(&mut self, now_ms: f64, reduced_motion: bool, settle: &Tween) -> bool {
        self.prune_holding(now_ms, reduced_motion, settle, &|_| false)
    }

    /// [`Self::prune`], except that finished exits `held` names keep their
    /// slot (shipping keeps a deleted card until its Trash request resolves)
    /// until the host stops holding them. Failed Trash uses [`Self::release`]
    /// with `keep_slot` to restore the card instead.
    pub fn prune_holding(
        &mut self,
        now_ms: f64,
        reduced_motion: bool,
        settle: &Tween,
        held: &dyn Fn(&str) -> bool,
    ) -> bool {
        if !self
            .exits
            .iter()
            .any(|(id, exit)| exit.finished(now_ms, reduced_motion) && !held(id))
        {
            return false;
        }
        let mut finished: Vec<String> = self
            .exits
            .iter()
            .filter(|(id, exit)| exit.finished(now_ms, reduced_motion) && !held(id))
            .map(|(id, _)| id.clone())
            .collect();
        // Removing N slots shrinks the far edge by N and rebases every
        // remaining card to index + shift - N. A younger exit may still hold
        // an older survivor at zero: preserving its screen position alone
        // would then put it outside the smaller window/scroll clip. Limit the
        // entire batch, not each removal separately. Finished exits are fully
        // transparent and must not block one another (including Clear all).
        let capacity = if reduced_motion {
            self.display.len()
        } else {
            self.display
                .iter()
                .enumerate()
                .filter(|(_, id)| {
                    !self
                        .exiting(id)
                        .is_some_and(|exit| exit.finished(now_ms, false))
                })
                .map(|(index, id)| {
                    (index as f64 + self.shift_slots(id, now_ms, false, settle)).max(0.0) as usize
                })
                .min()
                .unwrap_or(self.display.len())
        };
        finished.truncate(capacity);
        self.exits.retain(|(id, _)| !finished.contains(id));
        self.remove_slots(&finished);
        !finished.is_empty()
    }

    /// End `id`'s exit now. `keep_slot` leaves its display slot for the card
    /// returning to the stack (a failed Trash); otherwise the slot goes too.
    pub fn release(&mut self, id: &str, keep_slot: bool) -> bool {
        let was_exiting_settles = self.exiting(id).map(|exit| exit.settles);
        let before = self.exits.len();
        if keep_slot && was_exiting_settles == Some(true) {
            // A failed Trash restores the card, so its hole no longer contributes
            // to older cards' destinations. Keep their held presentation: the
            // returned slot does not reflow the layout like a removed slot does.
            if let Some(index) = self.display.iter().position(|existing| existing == id) {
                for (older, shift) in &mut self.shifts {
                    if self.display[..index].contains(older) {
                        shift.to -= 1.0;
                    }
                }
            }
        }
        self.exits.retain(|(exit, _)| exit != id);
        if !keep_slot {
            if was_exiting_settles == Some(true) {
                self.remove_slots(&[id.to_owned()]);
            } else {
                // Removing a live or non-settling card does not consume a
                // settling hole. Rebase older frozen exits, keep survivor
                // offsets non-negative, and recompute survivor destinations
                // from the remaining settling exits.
                let mut later_removed = 0;
                for existing in self.display.iter().rev() {
                    if existing == id {
                        later_removed += 1;
                    } else if later_removed > 0 {
                        if let Some((_, exit)) =
                            self.exits.iter_mut().find(|(exit, _)| exit == existing)
                        {
                            exit.frozen_shift -= f64::from(later_removed);
                        }
                        if let Some((_, shift)) =
                            self.shifts.iter_mut().find(|(shift, _)| shift == existing)
                        {
                            shift.from = (shift.from - f64::from(later_removed)).max(0.0);
                        }
                    }
                }
                self.display.retain(|existing| existing != id);
                self.shifts.retain(|(existing, _)| existing != id);
                for index in 0..self.shifts.len() {
                    let older = self.shifts[index].0.clone();
                    self.shifts[index].1.to = self.target_slots(&older);
                }
            }
        }
        self.exits.len() != before
    }

    /// Reflow advances older cards by a whole slot, even if they froze partway
    /// through a settle. Cancel it in both held exits and survivor trajectories.
    fn remove_slots(&mut self, removed: &[String]) {
        if removed.is_empty() {
            return;
        }
        let mut later_removed = 0;
        for id in self.display.iter().rev() {
            if removed.contains(id) {
                later_removed += 1;
            } else {
                if let Some((_, exit)) = self.exits.iter_mut().find(|(exit, _)| exit == id) {
                    exit.frozen_shift -= f64::from(later_removed);
                }
                if let Some((_, shift)) = self.shifts.iter_mut().find(|(shift, _)| shift == id) {
                    shift.from -= f64::from(later_removed);
                    shift.to -= f64::from(later_removed);
                }
            }
        }
        self.display.retain(|id| !removed.contains(id));
        self.shifts.retain(|(id, _)| !removed.contains(id));
    }

    /// Forget every exit at once (the stack collapsed, closed or rebuilt).
    pub fn clear(&mut self) {
        let exiting: Vec<String> = self.exits.drain(..).map(|(id, _)| id).collect();
        self.display.retain(|id| !exiting.contains(id));
        self.shifts.clear();
    }

    /// Milliseconds until the next exit or survivor settle ends, for hosts
    /// that schedule one wake-up instead of polling. A finished exit waiting
    /// only for its Trash reply needs no animation wake-up.
    pub fn next_finish_in_ms(&self, now_ms: f64, settle: &Tween) -> Option<f64> {
        self.exits
            .iter()
            .filter(|(_, exit)| !exit.finished(now_ms, false))
            .map(|(_, exit)| (exit.kind.hold_ms() - exit.elapsed_ms(now_ms)).max(0.0))
            .chain(self.shifts.iter().filter_map(|(_, shift)| {
                let remaining = shift.start_ms + settle.duration_ms - now_ms;
                (shift.from != shift.to && remaining > 0.0).then_some(remaining)
            }))
            .reduce(f64::min)
    }

    /// Whether any slot is still sliding or any exit animating.
    pub fn running(&self, now_ms: f64, reduced_motion: bool, settle: &Tween) -> bool {
        !reduced_motion && self.next_finish_in_ms(now_ms, settle).is_some()
    }

    /// Card slots (fractional while sliding) `id` has moved toward the stack
    /// anchor. A frozen exit may have a negative layout compensation. Older
    /// cards than an exiting one slide into its slot: bottom-anchored stacks
    /// move them down, top-anchored ones up.
    pub fn shift_slots(&self, id: &str, now_ms: f64, reduced_motion: bool, settle: &Tween) -> f64 {
        if let Some(exit) = self.exiting(id) {
            return exit.frozen_shift;
        }
        self.shifts
            .iter()
            .find(|(existing, _)| existing == id)
            .map_or(0.0, |(_, shift)| {
                shift.value(now_ms, reduced_motion, settle)
            })
    }

    fn target_slots(&self, id: &str) -> f64 {
        let Some(index) = self.display.iter().position(|existing| existing == id) else {
            return 0.0;
        };
        self.exits
            .iter()
            .filter(|(_, exit)| exit.settles)
            .filter(|(exit_id, _)| {
                self.display
                    .iter()
                    .position(|existing| existing == exit_id)
                    .is_some_and(|slot| slot > index)
            })
            .count() as f64
    }

    /// [`Self::shift_slots`] in points, positive downward.
    pub fn shift_px(
        &self,
        id: &str,
        now_ms: f64,
        reduced_motion: bool,
        settle: &Tween,
        top_anchor: bool,
    ) -> f64 {
        let direction = if top_anchor { -1.0 } else { 1.0 };
        self.shift_slots(id, now_ms, reduced_motion, settle) * THUMBNAIL_CARD_SLOT * direction
    }
}

/// Why the stack toolbar (Clear all, Collapse) appears or leaves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolbarCause {
    /// The pile expanded: [`Motion::PreviewToolbarIn`].
    Expand,
    /// The stack collapsed: [`Motion::PreviewToolbarOut`].
    Collapse,
    /// A Close or Delete left fewer than two live cards:
    /// [`Motion::PreviewToolbarExit`].
    Exit,
    /// Clear all: [`Motion::PreviewToolbarClear`].
    Clear,
    /// Anything else (a new capture, settings, a rebuild): no motion.
    Other,
}

/// The stack toolbar's presence: shown or hidden, plus the motion playing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StackToolbar {
    shown: bool,
    motion: Option<(Motion, f64)>,
}

impl StackToolbar {
    /// Report whether the toolbar belongs on screen now and why it changed.
    /// Returns whether its presence changed.
    pub fn set(&mut self, shown: bool, cause: ToolbarCause, now_ms: f64) -> bool {
        if shown == self.shown {
            return false;
        }
        self.shown = shown;
        self.motion = match (shown, cause) {
            (true, ToolbarCause::Expand) => Some((Motion::PreviewToolbarIn, now_ms)),
            (false, ToolbarCause::Collapse) => Some((Motion::PreviewToolbarOut, now_ms)),
            (false, ToolbarCause::Exit) => Some((Motion::PreviewToolbarExit, now_ms)),
            (false, ToolbarCause::Clear) => Some((Motion::PreviewToolbarClear, now_ms)),
            _ => None,
        };
        true
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// The motion playing, if any, and when it started.
    pub fn motion(&self) -> Option<(Motion, f64)> {
        self.motion
    }

    /// Pose to paint, or `None` when the toolbar is gone.
    pub fn pose(
        &self,
        tokens: &impl MotionTokens,
        now_ms: f64,
        reduced_motion: bool,
    ) -> Option<Pose> {
        let playing = self.motion.and_then(|(motion, started)| {
            let animation = motion.resolve(tokens)?;
            let elapsed = now_ms - started;
            animation
                .running(elapsed, reduced_motion)
                .then(|| animation.pose_at(elapsed, reduced_motion))
        });
        match (self.shown, playing) {
            (true, pose) => Some(pose.unwrap_or(Pose::REST)),
            (false, pose) => pose,
        }
    }

    /// Shipping disables pointer input while the toolbar enters or leaves.
    pub fn interactive(&self, tokens: &impl MotionTokens, now_ms: f64, reduced: bool) -> bool {
        self.shown && !self.running(tokens, now_ms, reduced)
    }

    /// Shipping keeps Collapse fully expanded while collapsing, and forces
    /// the resting icon during enter/exit/Clear. Neither accepts hover morphs.
    pub fn minimize_override(
        &self,
        tokens: &impl MotionTokens,
        now_ms: f64,
        reduced: bool,
    ) -> Option<bool> {
        self.running(tokens, now_ms, reduced)
            .then_some(matches!(self.motion, Some((Motion::PreviewToolbarOut, _))))
    }

    pub fn running(&self, tokens: &impl MotionTokens, now_ms: f64, reduced: bool) -> bool {
        self.motion.is_some_and(|(motion, started)| {
            motion
                .resolve(tokens)
                .is_some_and(|animation| animation.running(now_ms - started, reduced))
        })
    }
}

/// `--stack-fan-stagger`: each pile layer starts its fan transition this
/// much later per depth, so the lift cascades instead of moving as a slab.
pub const FAN_STAGGER_MS: f64 = 16.0;

/// Fan transition delay of a card's `transform`, `opacity`, `box-shadow` and
/// depth shade: `calc(var(--thumbnail-stack-pile-depth) * 16ms)`, the pose
/// depth ([`crate::preview::stack_pose_depth`]).
pub fn fan_delay_ms(depth: usize) -> f64 {
    crate::preview::stack_pose_depth(depth as f64) * FAN_STAGGER_MS
}

/// Fan transition delay of a card's media `filter`:
/// `calc(var(--thumbnail-stack-depth) * 16ms)`, the whole slot depth.
pub fn fan_media_delay_ms(depth: usize) -> f64 {
    depth as f64 * FAN_STAGGER_MS
}

/// The collapsed pile's hover fan with shipping's per-card stagger. Each card
/// runs its own CSS transition toward the target: a change mid-way starts
/// from where that card is, after its delay again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StackFan {
    open: bool,
    since_ms: f64,
    /// Each card's `(pose, media)` progress when the latest change began.
    from: Vec<(String, f64, f64)>,
}

impl StackFan {
    /// Retarget the fan. `cards` are the pile's `(id, depth)`; returns whether
    /// the target changed.
    pub fn set(
        &mut self,
        open: bool,
        now_ms: f64,
        cards: &[(&str, usize)],
        tween: &Tween,
        reduced_motion: bool,
    ) -> bool {
        if open == self.open {
            return false;
        }
        // Under reduced motion every card lands at once, and a later change
        // with motion back on must not replay a stale pose.
        let target = if open { 1.0 } else { 0.0 };
        self.from = cards
            .iter()
            .map(|&(id, depth)| {
                let (pose, media) = if reduced_motion {
                    (target, target)
                } else {
                    self.progress(id, depth, now_ms, tween, false)
                };
                (id.to_owned(), pose, media)
            })
            .collect();
        self.open = open;
        self.since_ms = now_ms;
        true
    }

    pub fn open(&self) -> bool {
        self.open
    }

    /// Eased `(pose, media)` progress of one card toward the fanned pose
    /// (0 = rest, 1 = fanned). A card the fan has not seen starts at rest.
    pub fn progress(
        &self,
        id: &str,
        depth: usize,
        now_ms: f64,
        tween: &Tween,
        reduced_motion: bool,
    ) -> (f64, f64) {
        let target = if self.open { 1.0 } else { 0.0 };
        let (from_pose, from_media) = self
            .from
            .iter()
            .find(|(card, ..)| card == id)
            .map_or((0.0, 0.0), |&(_, pose, media)| (pose, media));
        let elapsed = now_ms - self.since_ms;
        (
            tween.value(
                from_pose,
                target,
                elapsed - fan_delay_ms(depth),
                reduced_motion,
            ),
            tween.value(
                from_media,
                target,
                elapsed - fan_media_delay_ms(depth),
                reduced_motion,
            ),
        )
    }

    /// Whether any card down to depth `deepest` is still moving.
    pub fn running(&self, deepest: usize, now_ms: f64, tween: &Tween, reduced: bool) -> bool {
        let delay = fan_delay_ms(deepest).max(fan_media_delay_ms(deepest));
        tween.running(now_ms - self.since_ms - delay, reduced)
    }

    /// Milliseconds until the deepest card lands, as shipping's
    /// `thumbnailStackFanCollapseMs`: `--stack-fan-dur` plus the pose-depth
    /// stagger.
    pub fn settle_ms(deepest: usize, tween: &Tween) -> f64 {
        tween.duration_ms + fan_delay_ms(deepest)
    }
}

/// `THUMBNAIL_STACK_DRAG_SWAY_MAX_X_PX` / `_Y_PX`: the lean's bounds.
pub const DRAG_SWAY_MAX: (f64, f64) = (3.0, 2.0);
const DRAG_SWAY_WOBBLE_SPRING: f64 = 500.0;
const DRAG_SWAY_WOBBLE_DAMPING: f64 = 32.0;
const DRAG_SWAY_POINTER_SPEED_GAIN: f64 = 0.0012;
const DRAG_SWAY_DRIVE_IN_RATE: f64 = 55.0;
const DRAG_SWAY_DRIVE_OUT_RATE: f64 = 10.0;
/// The first sample after the lean starts counts as one 16 ms frame.
pub const DRAG_SWAY_DEFAULT_DT_MS: f64 = 16.0;
const DRAG_SWAY_MAX_DT_MS: f64 = 48.0;
const DRAG_SWAY_POSITION_EPSILON: f64 = 0.001;
const DRAG_SWAY_VELOCITY_EPSILON: f64 = 0.01;

/// Shipping's velocity-driven lean of a carried pile
/// (`tickThumbnailStackDragSwayState`): the pointer's speed sets a drive
/// the pile picks up quickly and releases gently, followed by an
/// under-damped spring, so the rear cards trail the carry, overshoot it a
/// little and ease back when it stops. Points, negative x for a rightward
/// carry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DragSway {
    position: (f64, f64),
    velocity: (f64, f64),
    drive: (f64, f64),
}

impl DragSway {
    /// Advance by a pointer step of `(dx, dy)` points over `dt_ms` (zero
    /// when the pointer held still this frame). Reduced motion never leans.
    pub fn tick(&mut self, dx: f64, dy: f64, dt_ms: f64, reduced_motion: bool) {
        if reduced_motion {
            *self = Self::default();
            return;
        }
        if !dt_ms.is_finite() || dt_ms <= 0.0 {
            return;
        }
        let dt = dt_ms.min(DRAG_SWAY_MAX_DT_MS) / 1000.0;
        let advance = |position: f64, velocity: f64, drive: f64, step: f64, max: f64| {
            let desired = (-(step / dt) * DRAG_SWAY_POINTER_SPEED_GAIN).clamp(-max, max);
            let rate = if step == 0.0 {
                DRAG_SWAY_DRIVE_OUT_RATE
            } else {
                DRAG_SWAY_DRIVE_IN_RATE
            };
            let drive = drive + (desired - drive) * (1.0 - (-rate * dt).exp());
            let velocity = velocity * (-DRAG_SWAY_WOBBLE_DAMPING * dt).exp()
                + (drive - position) * DRAG_SWAY_WOBBLE_SPRING * dt;
            let position = (position + velocity * dt).clamp(-max, max);
            // A clamp is a boundary, not stored momentum.
            let velocity = if position.abs() == max { 0.0 } else { velocity };
            (position, velocity, drive)
        };
        let x = advance(
            self.position.0,
            self.velocity.0,
            self.drive.0,
            dx,
            DRAG_SWAY_MAX.0,
        );
        let y = advance(
            self.position.1,
            self.velocity.1,
            self.drive.1,
            dy,
            DRAG_SWAY_MAX.1,
        );
        *self = Self {
            position: (x.0, y.0),
            velocity: (x.1, y.1),
            drive: (x.2, y.2),
        };
        if self.settled() {
            *self = Self::default();
        }
    }

    /// The lean now, `(--thumbnail-drag-sway-x, --thumbnail-drag-sway-y)`.
    pub fn offset(&self) -> (f64, f64) {
        self.position
    }

    /// `[position x, y, velocity x, y, drive x, y]`, for hosts that keep
    /// the state across an ABI.
    pub fn state(&self) -> [f64; 6] {
        [
            self.position.0,
            self.position.1,
            self.velocity.0,
            self.velocity.1,
            self.drive.0,
            self.drive.1,
        ]
    }

    pub fn from_state([px, py, vx, vy, dx, dy]: [f64; 6]) -> Self {
        Self {
            position: (px, py),
            velocity: (vx, vy),
            drive: (dx, dy),
        }
    }

    /// Nothing left to animate: well below a visible subpixel.
    pub fn settled(&self) -> bool {
        let small = |value: f64, epsilon: f64| value.abs() <= epsilon;
        small(self.position.0, DRAG_SWAY_POSITION_EPSILON)
            && small(self.position.1, DRAG_SWAY_POSITION_EPSILON)
            && small(self.drive.0, DRAG_SWAY_POSITION_EPSILON)
            && small(self.drive.1, DRAG_SWAY_POSITION_EPSILON)
            && small(self.velocity.0, DRAG_SWAY_VELOCITY_EPSILON)
            && small(self.velocity.1, DRAG_SWAY_VELOCITY_EPSILON)
    }
}

/// Collapse morph progress (0 = the 28 pt stack icon, 1 = the pill) for the
/// width tween and the icon/label crossfade tween.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinimizeMorph {
    /// 0…1 along the width change.
    pub width: f64,
    /// 0…1 along the icon-to-label crossfade.
    pub swap: f64,
}

impl MinimizeMorph {
    /// Icon opacity, horizontal slide (points, toward the pile edge) and
    /// scale: `opacity: 0; translateX(-8px) scale(0.8)` at the pill.
    pub fn icon(self) -> (f64, f64, f64) {
        (1.0 - self.swap, -8.0 * self.swap, 1.0 - 0.2 * self.swap)
    }

    /// Label opacity and horizontal slide: from `translateX(4px)` to rest.
    pub fn label(self) -> (f64, f64) {
        (self.swap, 4.0 * (1.0 - self.swap))
    }

    /// The control's width between the icon and the hover pill.
    pub fn width_between(self, rest: f64, hover: f64) -> f64 {
        rest + (hover - rest) * self.width
    }
}

/// Centre of the Delete control, where the ash front starts, mirrored with the
/// controls on right-anchored stacks.
pub fn delete_origin_x(card_width: f64, saved: bool, right_anchor: bool) -> f64 {
    let left = if saved {
        DELETE_ORIGIN_AFTER_CLOSE_X
    } else {
        DELETE_ORIGIN_FIRST_X
    };
    if right_anchor {
        card_width - left
    } else {
        left
    }
}

/// One dust chip (`ThumbnailDustParticle`). Coordinates are points in the
/// padded dust layer (`left`/`top`) and the card (`source*`); the camelCase
/// field names are the AppKit host's decoding contract.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DustParticle {
    pub id: u32,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub card_width: f64,
    pub card_height: f64,
    pub source_left: f64,
    pub source_top: f64,
    pub surface_width: f64,
    pub surface_height: f64,
    pub surface_offset_x: f64,
    pub surface_offset_y: f64,
    pub dx: f64,
    pub dy: f64,
    pub rotate: f64,
    pub delay_ms: f64,
    pub duration_ms: f64,
}

/// A chip's pose `elapsed` after the delete (`thumbnailDustVisualAt`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct DustVisual {
    pub opacity: f64,
    pub dx: f64,
    pub dy: f64,
    /// Degrees.
    pub rotate: f64,
    pub scale: f64,
    /// How far the chip has turned to ash: 0 draws it as a sharp piece of
    /// the card, so chips that have not left yet tile the card seamlessly;
    /// 1 as its blurred chip. Hosts with blurred chips crossfade the two.
    pub ash: f64,
    /// How round the chip's corners have gone, as a fraction of half its
    /// shorter side: 0 at rest, so the card stays seamless, growing as it
    /// breaks off so its edges read soft and gooey rather than cut.
    pub round: f64,
}

/// `mulberry32`: a small deterministic generator so a host can rebuild the
/// same dust for a card (and tests can pin it).
struct Mulberry32(u32);

impl Mulberry32 {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

fn grid_count(size: f64, target: f64, min: usize, max: usize) -> usize {
    ((size / target).round() as usize).clamp(min, max)
}

/// Slice a card into ash chips (`buildThumbnailDustParticles`): the delay
/// starts at the trash control and spreads radially with a ragged front;
/// chips drift up and outward, never down. `image` is the source media size
/// for the `object-fit: cover` crop.
pub fn dust_particles(
    card_width: f64,
    card_height: f64,
    image: (f64, f64),
    origin: (f64, f64),
    seed: u32,
) -> Vec<DustParticle> {
    let width = card_width.max(1.0);
    let height = card_height.max(1.0);
    let mut cols = grid_count(width, DUST_TARGET_CELL, 14, 24);
    let mut rows = grid_count(height, DUST_TARGET_CELL, 8, 16);
    if cols * rows > DUST_MAX_PARTICLES {
        let scale = (DUST_MAX_PARTICLES as f64 / (cols * rows) as f64).sqrt();
        cols = ((cols as f64 * scale).floor() as usize).max(10);
        rows = ((rows as f64 * scale).floor() as usize).max(6);
    }
    let mut random = Mulberry32(seed);
    let (origin_x, origin_y) = origin;
    let (image_width, image_height) = (image.0.max(1.0), image.1.max(1.0));
    let cover = (width / image_width).max(height / image_height);
    let (surface_width, surface_height) = (image_width * cover, image_height * cover);
    let (offset_x, offset_y) = (
        (width - surface_width) / 2.0,
        (height - surface_height) / 2.0,
    );
    let (cell_w, cell_h) = (width / cols as f64, height / rows as f64);
    let max_dist = (origin_x.max(width - origin_x))
        .hypot(origin_y.max(height - origin_y))
        .max(1.0);
    let mut particles = Vec::with_capacity(cols * rows);
    for row in 0..rows {
        for col in 0..cols {
            let left = col as f64 * cell_w;
            let top = row as f64 * cell_h;
            let (cx, cy) = (left + cell_w / 2.0, top + cell_h / 2.0);
            let wave = (cx - origin_x).hypot(cy - origin_y) / max_dist;
            let angle = (cy - origin_y).atan2(cx - origin_x);
            let wobble = (angle * 2.7 + wave * 5.5).sin() * 0.07 * wave;
            let scatter = (random.next() - 0.5) * 0.34 * wave * wave;
            let delay_norm = (wave + wobble + scatter).clamp(0.0, 1.12);
            let jitter = random.next() * (18.0 + wave * 140.0);
            let away_x = (cx - origin_x) / max_dist;
            let dx = away_x * (12.0 + random.next() * 26.0) + (random.next() - 0.5) * 22.0;
            let dy = -36.0 - random.next() * 58.0;
            let rotate = (random.next() - 0.5) * 120.0;
            let duration = 780.0 + (random.next() * 320.0 + wave * 80.0).floor();
            particles.push(DustParticle {
                id: particles.len() as u32,
                left: left + DUST_LAYER_PAD,
                top: top + DUST_LAYER_PAD,
                // Slight overlap hides sub-pixel gaps between chips.
                width: cell_w + 0.55,
                height: cell_h + 0.55,
                card_width: width,
                card_height: height,
                source_left: left,
                source_top: top,
                surface_width,
                surface_height,
                surface_offset_x: offset_x,
                surface_offset_y: offset_y,
                dx,
                dy,
                rotate,
                delay_ms: (delay_norm * DISSOLVE_WAVE_MS + jitter).floor(),
                duration_ms: duration,
            });
        }
    }
    particles
}

/// `THUMBNAIL_DUST_EASE` over each chip's flight.
const DUST_EASE: CubicBezier = CubicBezier {
    x1: 0.28,
    y1: 0.0,
    x2: 0.12,
    y2: 1.0,
};
const DUST_LIFT_AT: f64 = 0.14;
/// A chip breaks off sharp and has turned to ash this far into its eased
/// flight (about 0.2 s).
pub const DUST_ASH_AT: f64 = 0.3;
/// How round a chip that has broken off gets ([`DustVisual::round`]).
pub const DUST_ROUND: f64 = 0.5;

/// Hosts draw a chip's sharp piece this many points past its cell on every
/// side (clamped to the card). Resting pieces show the same pixels where
/// they overlap, so antialiased piece edges cannot open seams in the card.
pub const DUST_PIECE_BLEED: f64 = 1.0;

/// `thumbnailDustVisualAt`: the flight eases once, then the explicit keys mix
/// linearly (opacity 1 → .72 at half → 0 at 82 %).
pub fn dust_visual_at(particle: &DustParticle, elapsed_ms: f64) -> DustVisual {
    let local = elapsed_ms - particle.delay_ms;
    if local <= 0.0 || local.is_nan() {
        return DustVisual {
            opacity: 1.0,
            dx: 0.0,
            dy: 0.0,
            rotate: 0.0,
            scale: 1.0,
            ash: 0.0,
            round: 0.0,
        };
    }
    let t = DUST_EASE.ease((local / particle.duration_ms.max(1.0)).min(1.0));
    let keys = [
        (0.0, 1.0),
        (DUST_LIFT_AT, 1.0),
        (0.5, 0.72),
        (0.82, 0.0),
        (1.0, 0.0),
    ];
    let opacity = keys
        .windows(2)
        .find(|pair| t <= pair[1].0)
        .map_or(0.0, |pair| {
            let (a, b) = (pair[0], pair[1]);
            a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0)
        });
    let mix = |a: f64, b: f64, f: f64| a + (b - a) * f;
    let (from, to, f) = if t <= DUST_LIFT_AT {
        (
            (0.0, 0.0, 0.0, 1.0),
            (0.06, 0.06, 0.08, 0.98),
            t / DUST_LIFT_AT,
        )
    } else {
        (
            (0.06, 0.06, 0.08, 0.98),
            (1.0, 1.0, 1.0, 0.18),
            (t - DUST_LIFT_AT) / (1.0 - DUST_LIFT_AT),
        )
    };
    DustVisual {
        opacity,
        dx: particle.dx * mix(from.0, to.0, f),
        dy: particle.dy * mix(from.1, to.1, f),
        rotate: particle.rotate * mix(from.2, to.2, f),
        scale: mix(from.3, to.3, f),
        ash: (t / DUST_ASH_AT).min(1.0),
        round: {
            let f = (t / DUST_ASH_AT).min(1.0);
            DUST_ROUND * f * f * (3.0 - 2.0 * f)
        },
    }
}

/// Goo between neighbouring chips: as one breaks off, a neck of the card
/// stretches from its edge to its neighbour's, thins, and snaps once the
/// edges are this many points apart.
pub const DUST_GOO_REACH: f64 = 8.0;
/// The neck runs this far under each chip, so it joins them.
const DUST_GOO_TUCK: f64 = 1.5;
/// The neck is this wide a strip of the card across the shared edge,
/// stretched between the chips.
pub const DUST_GOO_STRIP: f64 = 3.0;

/// Two chips sharing an edge: `b` right of `a`, or below it (`vertical`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DustNeighbours {
    pub a: usize,
    pub b: usize,
    pub vertical: bool,
}

/// Every pair of chips sharing an edge in [`dust_particles`]' row-major grid.
pub fn dust_neighbours(particles: &[DustParticle]) -> Vec<DustNeighbours> {
    let Some(first) = particles.first() else {
        return Vec::new();
    };
    let cols = particles
        .iter()
        .take_while(|p| p.source_top == first.source_top)
        .count()
        .max(1);
    let mut pairs = Vec::with_capacity(particles.len() * 2);
    for a in 0..particles.len() {
        if (a + 1) % cols != 0 && a + 1 < particles.len() {
            pairs.push(DustNeighbours {
                a,
                b: a + 1,
                vertical: false,
            });
        }
        if a + cols < particles.len() {
            pairs.push(DustNeighbours {
                a,
                b: a + cols,
                vertical: true,
            });
        }
    }
    pairs
}

/// A neck between two chips `elapsed` after the delete: a strip of the card
/// across their shared edge (`source_*`, card points), drawn `width` by
/// `height` around (`x`, `y`) in the padded dust layer and turned `rotate`
/// degrees clockwise, as the chips are, under the chips.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct DustBridge {
    pub x: f64,
    pub y: f64,
    pub rotate: f64,
    pub width: f64,
    pub height: f64,
    pub opacity: f64,
    pub source_left: f64,
    pub source_top: f64,
    pub source_width: f64,
    pub source_height: f64,
}

/// The neck between `pair` `elapsed` after the delete, while one of them
/// has started to leave, their facing edges are within [`DUST_GOO_REACH`]
/// and neither has turned to ash. It thins and fades as it stretches.
pub fn dust_bridge_at(
    particles: &[DustParticle],
    pair: DustNeighbours,
    elapsed_ms: f64,
) -> Option<DustBridge> {
    let (a, b) = (particles.get(pair.a)?, particles.get(pair.b)?);
    if elapsed_ms.is_nan() || elapsed_ms <= a.delay_ms.min(b.delay_ms) {
        return None;
    }
    let (va, vb) = (dust_visual_at(a, elapsed_ms), dust_visual_at(b, elapsed_ms));
    dust_bridge_from_visuals(a, b, &va, &vb, pair.vertical)
}

/// Like [`dust_bridge_at`], reusing precomputed per-particle [`DustVisual`]s
/// when painting all chips and bridges for a frame.
pub fn dust_bridge_from_visuals(
    a: &DustParticle,
    b: &DustParticle,
    va: &DustVisual,
    vb: &DustVisual,
    vertical: bool,
) -> Option<DustBridge> {
    let ash = va.ash.max(vb.ash);
    if ash >= 1.0 {
        return None;
    }
    // Centres do not depend on rotation (`local = (0, 0)`), avoiding two
    // redundant `sin_cos()` calls per bridge.
    let ca = (
        a.left + a.width / 2.0 + va.dx,
        a.top + a.height / 2.0 + va.dy,
    );
    let cb = (
        b.left + b.width / 2.0 + vb.dx,
        b.top + b.height / 2.0 + vb.dy,
    );
    let (from, to) = if vertical {
        let (sa, ca_rot) = va.rotate.to_radians().sin_cos();
        let (sb, cb_rot) = vb.rotate.to_radians().sin_cos();
        let ay = a.height / 2.0 * va.scale;
        let by = -b.height / 2.0 * vb.scale;
        (
            (ca.0 - sa * ay, ca.1 + ca_rot * ay),
            (cb.0 - sb * by, cb.1 + cb_rot * by),
        )
    } else {
        let (sa, ca_rot) = va.rotate.to_radians().sin_cos();
        let (sb, cb_rot) = vb.rotate.to_radians().sin_cos();
        let ax = a.width / 2.0 * va.scale;
        let bx = -b.width / 2.0 * vb.scale;
        (
            (ca.0 + ca_rot * ax, ca.1 + sa * ax),
            (cb.0 + cb_rot * bx, cb.1 + sb * bx),
        )
    };
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let gap_sq = dx * dx + dy * dy;
    if gap_sq >= DUST_GOO_REACH * DUST_GOO_REACH {
        return None;
    }
    let gap = gap_sq.sqrt();
    let stretch = gap / DUST_GOO_REACH;
    // Gone before the pieces have turned to ash.
    let melt = ((ash - 0.6) / 0.4).clamp(0.0, 1.0);
    let rem = 1.0 - stretch;
    let opacity =
        va.opacity.min(vb.opacity) * (rem * rem.sqrt()) * (1.0 - melt * melt * (3.0 - 2.0 * melt));
    if opacity <= 0.0 {
        return None;
    }
    // Along the line between the chips' centres, so it never flips.
    let along = (cb.1 - ca.1).atan2(cb.0 - ca.0).to_degrees();
    let scale = va.scale.min(vb.scale);
    let length = gap + 2.0 * DUST_GOO_TUCK;
    let (x, y) = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
    let half = DUST_GOO_STRIP / 2.0;
    Some(if vertical {
        let edge = a.width.min(b.width);
        DustBridge {
            x,
            y,
            rotate: along - 90.0,
            width: edge * scale * (0.85 - 0.5 * stretch),
            height: length,
            opacity,
            source_left: a.source_left,
            source_top: b.source_top - half,
            source_width: edge,
            source_height: DUST_GOO_STRIP,
        }
    } else {
        let edge = a.height.min(b.height);
        DustBridge {
            x,
            y,
            rotate: along,
            width: length,
            height: edge * scale * (0.85 - 0.5 * stretch),
            opacity,
            source_left: b.source_left - half,
            source_top: a.source_top,
            source_width: DUST_GOO_STRIP,
            source_height: edge,
        }
    })
}

/// `cubic-bezier(0.33, 0, 0.2, 1)`: the dust clip.
const CLIP_EASE: CubicBezier = CubicBezier {
    x1: 0.33,
    y1: 0.0,
    x2: 0.2,
    y2: 1.0,
};

/// A dissolving card's dust layer `elapsed` after Delete. The card itself,
/// controls included, is hidden from the first frame: the chips are pieces
/// of a snapshot of it (sharp until they leave, [`DustVisual::ash`]), so the
/// card and its controls break apart only where the ash front has reached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DustFrame {
    /// How far the dust clip has opened: 0 clips chips to the card's rounded
    /// rect, 1 lets them fly across the whole padded layer.
    pub clip_open: f64,
    /// `thumbnail-dust-clip` opacity of the whole dust layer.
    pub layer_opacity: f64,
}

pub fn dust_frame(elapsed_ms: f64, reduced_motion: bool) -> DustFrame {
    if reduced_motion {
        return DustFrame {
            clip_open: 1.0,
            layer_opacity: 0.0,
        };
    }
    let clip = (elapsed_ms / DUST_CLIP_MS).clamp(0.0, 1.0);
    let clip_open = if clip <= 0.08 {
        0.0
    } else {
        CLIP_EASE.ease(((clip - 0.08) / 0.62).min(1.0))
    };
    let layer_opacity = if clip <= 0.7 {
        1.0
    } else {
        1.0 - CLIP_EASE.ease(((clip - 0.7) / 0.2).min(1.0))
    };
    DustFrame {
        clip_open,
        layer_opacity,
    }
}

/// The dissolving card's shadow and outline opacity
/// ([`Transition::PreviewDeleteFrameFade`]).
pub fn delete_frame_opacity(tokens: &impl MotionTokens, elapsed_ms: f64, reduced: bool) -> f64 {
    Transition::PreviewDeleteFrameFade
        .resolve(tokens)
        .map_or(0.0, |tween| tween.value(1.0, 0.0, elapsed_ms, reduced))
}

/// Every exit and settle timing for hosts that read them over the ABI.
pub fn exit_catalog() -> serde_json::Value {
    let kind = |kind: ExitKind| {
        serde_json::json!({
            "hold_ms": kind.hold_ms(),
            "settle_delay_ms": kind.settle_delay_ms(),
        })
    };
    serde_json::json!({
        "dismiss": kind(ExitKind::Dismiss),
        "dust": kind(ExitKind::Dust),
        "delete_fallback": kind(ExitKind::DeleteFallback),
        "clear_stagger_ms": CLEAR_STAGGER_MS,
        "clear_stagger_max_ms": CLEAR_STAGGER_MAX_MS,
        "dust_pad": DUST_LAYER_PAD,
        "delete_origin": {
            "first_x": DELETE_ORIGIN_FIRST_X,
            "after_close_x": DELETE_ORIGIN_AFTER_CLOSE_X,
            "y": DELETE_ORIGIN_Y,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fan_tween() -> Tween {
        Tween {
            duration_ms: 200.0,
            easing: CubicBezier::LINEAR,
        }
    }

    #[test]
    fn drag_sway_trails_the_carry_and_settles_at_rest() {
        let mut sway = DragSway::default();
        assert!(sway.settled());
        // A fast rightward carry leans the pile left, within its bounds, and
        // the under-damped spring carries it past the drive it follows.
        let mut overshot = false;
        for _ in 0..10 {
            sway.tick(30.0, 0.0, 16.0, false);
            overshot |= sway.offset().0 < sway.state()[4];
        }
        let (x, y) = sway.offset();
        assert!(x < -1.0 && x >= -DRAG_SWAY_MAX.0, "{x}");
        assert_eq!(y, 0.0);
        assert!(overshot, "the lean overshoots its drive");
        // Stopping lets it ease back and settle exactly at rest.
        for _ in 0..240 {
            sway.tick(0.0, 0.0, 16.0, false);
        }
        assert!(sway.settled() && sway.offset() == (0.0, 0.0));
        // Clamped at its bound, and reduced motion never leans.
        sway.tick(0.0, 5_000.0, 16.0, false);
        for _ in 0..20 {
            sway.tick(0.0, 5_000.0, 16.0, false);
        }
        assert!(sway.offset().1 >= -DRAG_SWAY_MAX.1);
        sway.tick(40.0, 40.0, 16.0, true);
        assert_eq!(sway, DragSway::default());
    }

    #[test]
    fn the_hover_fan_staggers_each_layer_by_its_depth() {
        let tween = fan_tween();
        let cards = [("front", 0), ("one", 1), ("two", 2)];
        let mut fan = StackFan::default();
        assert!(fan.set(true, 1_000.0, &cards, &tween, false));
        assert!(!fan.set(true, 1_010.0, &cards, &tween, false));
        // 16 ms per pose depth for the transform, per slot depth for the blur.
        assert_eq!(fan_delay_ms(0), 0.0);
        let pose_one = crate::preview::stack_pose_depth(1.0) * 16.0;
        assert!((fan_delay_ms(1) - pose_one).abs() < 1e-6);
        assert_eq!(fan_media_delay_ms(2), 32.0);
        assert_eq!(fan.progress("front", 0, 1_100.0, &tween, false), (0.5, 0.5));
        let (pose, media) = fan.progress("two", 2, 1_100.0, &tween, false);
        assert!((pose - (100.0 - fan_delay_ms(2)) / 200.0).abs() < 1e-6);
        assert!((media - 68.0 / 200.0).abs() < 1e-6);
        // Nothing of a deeper card moves before its delay.
        assert_eq!(fan.progress("two", 2, 1_010.0, &tween, false), (0.0, 0.0));
        assert!(fan.running(2, 1_210.0, &tween, false));
        assert!(!fan.running(2, 1_232.0, &tween, false));
        assert!((StackFan::settle_ms(2, &tween) - (200.0 + fan_delay_ms(2))).abs() < 1e-6);
        // Reversing mid-way starts each card from where it is, delayed again.
        assert!(fan.set(false, 1_100.0, &cards, &tween, false));
        assert_eq!(fan.progress("front", 0, 1_100.0, &tween, false), (0.5, 0.5));
        let (pose, _) = fan.progress("two", 2, 1_110.0, &tween, false);
        assert!((pose - (100.0 - fan_delay_ms(2)) / 200.0).abs() < 1e-6);
        assert_eq!(fan.progress("front", 0, 1_300.0, &tween, false), (0.0, 0.0));
        // Reduced motion lands at once.
        assert!(fan.set(true, 2_000.0, &cards, &tween, true));
        assert_eq!(fan.progress("two", 2, 2_000.0, &tween, true), (1.0, 1.0));
        assert!(!fan.running(2, 2_000.0, &tween, true));
    }

    struct Shipping;
    impl MotionTokens for Shipping {
        fn duration_ms(&self, token: &str) -> Option<f64> {
            Some(match token {
                "dur-1" => 90.,
                "dur-2" => 140.,
                "dur-3" => 200.,
                "dur-4" => 280.,
                _ => return None,
            })
        }
        fn easing(&self, token: &str) -> Option<[f64; 4]> {
            Some(match token {
                "ease-out" => [0.16, 1., 0.3, 1.],
                "ease-standard" => [0.2, 0.8, 0.2, 1.],
                "ease-in" => [0.4, 0., 1., 1.],
                "ease-in-out" => [0.45, 0., 0.55, 1.],
                _ => return None,
            })
        }
    }

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn settle() -> Tween {
        let settle = Transition::PreviewStackSettle.resolve(&Shipping).unwrap();
        assert_eq!(settle, settle_tween());
        settle
    }

    #[test]
    fn exits_hold_their_slot_while_older_cards_settle_after_the_delay() {
        let settle = settle();
        let mut exits = StackExits::default();
        let mut live = ids(&["a", "b", "c"]);
        exits.sync(&live);
        assert!(exits.begin(&live, "b", ExitKind::Dismiss, 1_000., 0., true, &settle));
        assert!(!exits.begin(&live, "b", ExitKind::Dismiss, 1_000., 0., true, &settle));
        live.retain(|id| id != "b");
        exits.sync(&live);
        assert_eq!(
            exits.display_ids(),
            ["a", "b", "c"],
            "the exiting card keeps its slot"
        );
        assert_eq!(exits.display_count(), 3);
        // Before the 450 ms streak finishes nothing moves.
        assert_eq!(exits.shift_slots("a", 1_449., false, &settle), 0.);
        let mid = exits.shift_slots("a", 1_450. + 290., false, &settle);
        assert!(mid > 0. && mid < 1., "{mid}");
        assert_eq!(exits.shift_slots("a", 1_450. + 580., false, &settle), 1.);
        // Newer cards and the exiting card itself stay put.
        assert_eq!(exits.shift_slots("c", 2_000., false, &settle), 0.);
        assert_eq!(exits.shift_slots("b", 2_000., false, &settle), 0.);
        assert_eq!(
            exits.shift_px("a", 2_100., false, &settle, false),
            THUMBNAIL_CARD_SLOT
        );
        assert_eq!(
            exits.shift_px("a", 2_100., false, &settle, true),
            -THUMBNAIL_CARD_SLOT
        );
        assert!(exits.running(2_000., false, &settle));
        assert_eq!(exits.next_finish_in_ms(2_000., &settle), Some(30.));
        assert!(!exits.prune(2_029., false, &settle));
        assert!(exits.prune(2_030., false, &settle));
        assert_eq!(exits.display_ids(), ["a", "c"]);
        assert!(exits.is_empty() && !exits.running(2_030., false, &settle));
        assert_eq!(exits.shift_slots("a", 2_030., false, &settle), 0.);
    }

    #[test]
    fn a_held_exit_keeps_its_slot_until_released() {
        let settle = settle_tween();
        let live = ["a".to_owned(), "b".to_owned()];
        let mut exits = StackExits::default();
        exits.sync(&live);
        assert!(exits.begin(&live, "b", ExitKind::Dust, 0., 0., true, &settle));
        let done = ExitKind::Dust.hold_ms();
        // A held exit outlives its hold without asking for a wake-up.
        assert!(!exits.prune_holding(done, false, &settle, &|id| id == "b"));
        assert!(exits.exiting("b").is_some());
        assert_eq!(exits.next_finish_in_ms(done, &settle), None);
        assert!(!exits.running(done, false, &settle));
        // Released for a card coming back, its slot stays in place.
        assert!(exits.release("b", true));
        exits.sync(&live);
        assert_eq!(exits.display_ids(), ["a", "b"]);
        // Released for good, the slot goes too.
        assert!(exits.begin(&live, "b", ExitKind::Dust, 0., 0., true, &settle));
        assert!(exits.release("b", false));
        assert_eq!(exits.display_ids(), ["a"]);
        assert!(!exits.release("b", false));
    }

    #[test]
    fn second_dust_dismissal_before_settle_preserves_the_top_cards_screen_position() {
        // A linear curve gives independently calculable intermediate positions.
        // The first source has faded by 550 ms, but its slot waits until 1800 ms.
        let settle = Tween {
            duration_ms: 580.,
            easing: CubicBezier::LINEAR,
        };
        for top_anchor in [false, true] {
            let mut exits = StackExits::default();
            let mut live = ids(&["top", "middle", "bottom"]);
            let direction = if top_anchor { -1. } else { 1. };
            let screen_y = |exits: &StackExits, now: f64| {
                let later = exits.display_count() - 1; // "top" is the oldest.
                -(later as f64) * THUMBNAIL_CARD_SLOT * direction
                    + exits.shift_px("top", now, false, &settle, top_anchor)
            };
            assert!(exits.begin(&live, "bottom", ExitKind::Dust, 0., 0., true, &settle));
            live.pop();
            exits.sync(&live);
            assert_eq!(
                screen_y(&exits, 1_400.),
                -2. * THUMBNAIL_CARD_SLOT * direction
            );

            // Re-entrant Delete must neither discard the first held slot nor
            // replace its unfinished trajectory with the smaller live layout.
            assert!(exits.begin(&live, "middle", ExitKind::Dust, 1_400., 0., true, &settle));
            live.pop();
            exits.sync(&live);
            assert_eq!(exits.display_ids(), ["top", "middle", "bottom"]);
            assert_eq!(
                screen_y(&exits, 1_400.),
                -2. * THUMBNAIL_CARD_SLOT * direction
            );
            assert_eq!(
                screen_y(&exits, 1_799.),
                -2. * THUMBNAIL_CARD_SLOT * direction
            );
            assert_eq!(
                screen_y(&exits, 2_090.),
                -2. * THUMBNAIL_CARD_SLOT * direction
            );
            assert_eq!(
                screen_y(&exits, 2_380.),
                -2. * THUMBNAIL_CARD_SLOT * direction
            );

            let before = screen_y(&exits, 2_900.);
            assert!(!exits.prune(2_900., false, &settle));
            assert_eq!(exits.display_ids(), ["top", "middle", "bottom"]);
            assert_eq!(screen_y(&exits, 2_900.), before);
            assert_eq!(
                exits.shift_slots("top", 2_900., false, &settle),
                0.,
                "the survivor remains inside the held viewport, not at a negative shift"
            );
            assert_eq!(
                screen_y(&exits, 3_199.),
                -2. * THUMBNAIL_CARD_SLOT * direction
            );
            assert!((screen_y(&exits, 3_490.) + THUMBNAIL_CARD_SLOT * direction).abs() < 1e-6);
            assert!(!exits.prune(3_489., false, &settle));
            assert!(exits.prune(3_490., false, &settle));
            assert_eq!(exits.display_ids(), ["top", "middle"]);
            assert!(exits.shift_slots("top", 3_490., false, &settle).abs() < 1e-6);
            assert_eq!(screen_y(&exits, 3_780.), 0.);
            assert!(exits.prune(4_300., false, &settle));
            assert_eq!(exits.display_ids(), ["top"]);
            assert_eq!(screen_y(&exits, 4_300.), 0.);
        }
    }

    #[test]
    fn reentrant_dust_at_zero_start_and_after_pruning_keeps_current_positions() {
        let settle = Tween {
            duration_ms: 580.,
            easing: CubicBezier::LINEAR,
        };
        for second_at in [1_799., 1_800., 1_801., 2_901.] {
            for top_anchor in [false, true] {
                let mut exits = StackExits::default();
                let mut live = ids(&["top", "middle", "bottom"]);
                let direction = if top_anchor { -1. } else { 1. };
                let screen_y = |exits: &StackExits, now: f64| {
                    -((exits.display_count() - 1) as f64) * THUMBNAIL_CARD_SLOT * direction
                        + exits.shift_px("top", now, false, &settle, top_anchor)
                };
                assert!(exits.begin(&live, "bottom", ExitKind::Dust, 0., 0., true, &settle));
                live.pop();
                exits.prune(second_at, false, &settle);
                let before = screen_y(&exits, second_at);
                let first_progress = ((second_at - 1_800.) / 580.).clamp(0., 1.);
                assert!(
                    (before
                        - (-2. * THUMBNAIL_CARD_SLOT + THUMBNAIL_CARD_SLOT * first_progress)
                            * direction)
                        .abs()
                        < 1e-6
                );
                let middle_shift = exits.shift_slots("middle", second_at, false, &settle);
                assert!(exits.begin(
                    &live,
                    "middle",
                    ExitKind::Dust,
                    second_at,
                    0.,
                    true,
                    &settle
                ));
                live.pop();
                exits.sync(&live);
                assert_eq!(
                    screen_y(&exits, second_at),
                    before,
                    "{second_at}/{top_anchor}"
                );
                assert_eq!(exits.exiting("middle").unwrap().frozen_shift, middle_shift);
                // Zero and a just-started first settle must both hold throughout
                // the second dust, including when the first slot is pruned.
                let held = second_at + 1_799.;
                assert!((screen_y(&exits, held) - before).abs() < 1e-6);
                exits.prune(held, false, &settle);
                assert!((screen_y(&exits, held) - before).abs() < 1e-6);
                assert!(exits.shift_slots("top", held, false, &settle) >= 0.);
                // The second settle covers the entire outstanding distance,
                // not a fresh single-slot offset from the previous target.
                let halfway = second_at + 1_800. + 290.;
                assert!((screen_y(&exits, halfway) - before * 0.5).abs() < 1e-6);
                let done = second_at + 2_900.;
                assert!(screen_y(&exits, done).abs() < 1e-6);
                assert!(exits.prune(done, false, &settle));
                assert_eq!(exits.display_ids(), ["top"]);
                assert!(screen_y(&exits, done).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn partial_settles_keep_screen_positions_when_an_earlier_exit_slot_disappears() {
        let settle = Tween {
            duration_ms: 580.,
            easing: CubicBezier::LINEAR,
        };
        for release_after_trash in [false, true] {
            for top_anchor in [false, true] {
                let mut exits = StackExits::default();
                let mut live = ids(&["a", "b", "c", "d"]);
                assert!(exits.begin(&live, "c", ExitKind::Dust, 0., 0., true, &settle));
                live.retain(|id| id != "c");
                assert!(exits.begin(&live, "b", ExitKind::Dust, 2_000., 0., true, &settle));
                live.retain(|id| id != "b");
                exits.sync(&live);
                let frozen = 200. / 580.;
                assert!((exits.exiting("b").unwrap().frozen_shift - frozen).abs() < 1e-6);

                // Screen position relative to the newest card: slot layout
                // reverses at the top anchor, while the shift reverses with it.
                let screen_y = |exits: &StackExits, id: &str, now: f64| {
                    let index = exits
                        .display_ids()
                        .iter()
                        .position(|item| item == id)
                        .unwrap();
                    let later = exits.display_count() - index - 1;
                    let direction = if top_anchor { -1. } else { 1. };
                    -(later as f64) * THUMBNAIL_CARD_SLOT * direction
                        + exits.shift_px(id, now, false, &settle, top_anchor)
                };
                let before = ["a", "b", "d"].map(|id| screen_y(&exits, id, 2_900.));
                if release_after_trash {
                    assert!(!exits.prune_holding(2_900., false, &settle, &|id| id == "c"));
                }
                // Even after the Trash reply, the held survivor has not moved
                // a whole slot. Removing c would clip a at the far edge.
                assert!(!exits.prune(2_900., false, &settle));
                assert_eq!(exits.display_ids(), ["a", "b", "c", "d"]);
                for (id, y) in ["a", "b", "d"].into_iter().zip(before) {
                    assert!((screen_y(&exits, id, 2_900.) - y).abs() < 1e-6, "{id}");
                }
                assert!((exits.exiting("b").unwrap().frozen_shift - frozen).abs() < 1e-6);
                let before = ["a", "b", "d"].map(|id| screen_y(&exits, id, 4_090.));
                assert!(exits.prune(4_090., false, &settle));
                assert_eq!(exits.display_ids(), ["a", "b", "d"]);
                for (id, y) in ["a", "b", "d"].into_iter().zip(before) {
                    assert!((screen_y(&exits, id, 4_090.) - y).abs() < 1e-6, "{id}");
                }
                assert!((exits.exiting("b").unwrap().frozen_shift - (frozen - 1.)).abs() < 1e-6);

                // The last held removal also swaps settled shift for layout
                // without displacing the remaining previews.
                let before = screen_y(&exits, "a", 4_900.);
                assert!(exits.prune(4_900., false, &settle));
                assert_eq!(exits.display_ids(), ["a", "d"]);
                assert!((screen_y(&exits, "a", 4_900.) - before).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn failed_trash_during_a_later_hold_removes_only_its_destination() {
        let settle = Tween {
            duration_ms: 580.,
            easing: CubicBezier::LINEAR,
        };
        let mut exits = StackExits::default();
        let live = ids(&["top", "middle", "bottom"]);
        exits.begin(&live, "bottom", ExitKind::Dust, 0., 0., true, &settle);
        exits.begin(
            &live[..2],
            "middle",
            ExitKind::Dust,
            1_400.,
            0.,
            true,
            &settle,
        );
        assert_eq!(exits.shift_slots("top", 2_900., false, &settle), 0.);
        assert!(exits.release("bottom", true));
        assert_eq!(exits.display_ids(), ["top", "middle", "bottom"]);
        assert_eq!(exits.shift_slots("top", 2_900., false, &settle), 0.);
        assert_eq!(exits.shift_slots("top", 3_199., false, &settle), 0.);
        assert!((exits.shift_slots("top", 3_490., false, &settle) - 0.5).abs() < 1e-6);
        assert_eq!(exits.shift_slots("top", 3_780., false, &settle), 1.);
    }

    #[test]
    fn a_shorter_new_exit_cannot_advance_an_existing_dust_deadline() {
        let settle = settle();
        let mut exits = StackExits::default();
        let live = ids(&["top", "middle", "bottom"]);
        exits.begin(&live, "bottom", ExitKind::Dust, 0., 0., true, &settle);
        exits.begin(
            &live[..2],
            "middle",
            ExitKind::Dismiss,
            500.,
            0.,
            true,
            &settle,
        );
        assert_eq!(exits.shift_slots("top", 1_799., false, &settle), 0.);
        assert_eq!(exits.shift_slots("top", 2_380., false, &settle), 2.);
    }

    #[test]
    fn batched_removal_rebases_only_exits_older_than_the_removed_slots() {
        let settle = Tween {
            duration_ms: 580.,
            easing: CubicBezier::LINEAR,
        };
        let mut exits = StackExits::default();
        let live = ids(&["a", "b", "c", "d", "e"]);
        for id in ["c", "d"] {
            exits.begin(&live, id, ExitKind::Dust, 0., 0., true, &settle);
        }
        exits.begin(&live, "b", ExitKind::Dust, 2_000., 0., true, &settle);
        exits.begin(&live, "e", ExitKind::Dust, 2_100., 0., true, &settle);
        let before = exits.exiting("b").unwrap().frozen_shift;
        assert!((before - 2. * 200. / 580.).abs() < 1e-6);
        assert!(!exits.prune(2_900., false, &settle));
        assert_eq!(exits.display_ids(), ["a", "b", "c", "d", "e"]);
        assert!(exits.prune(4_480., false, &settle));
        assert_eq!(exits.display_ids(), ["a", "b", "d", "e"]);
        assert_eq!(exits.exiting("b").unwrap().frozen_shift, before - 1.);
        assert!(
            !exits.prune(4_480., false, &settle),
            "two independent one-slot releases would clip b"
        );
        assert_eq!(exits.exiting("e").unwrap().frozen_shift, 0.);
        assert!(exits.release("b", true));
        assert_eq!(
            exits.display_ids(),
            ["a", "b", "d", "e"],
            "failed Trash retains its slot"
        );
        assert!(exits.prune(4_480., false, &settle));
        assert_eq!(exits.display_ids(), ["a", "b", "e"]);
        assert_eq!(exits.exiting("e").unwrap().frozen_shift, 0.);
    }

    #[test]
    fn a_younger_dust_hold_keeps_the_viewport_for_every_exit_kind() {
        let settle = settle();
        for (kind, second_at) in [
            (ExitKind::Dust, 1_600.),
            (ExitKind::Dismiss, 400.),
            (ExitKind::DeleteFallback, 300.),
        ] {
            let mut exits = StackExits::default();
            let live = ids(&["oldest", "middle", "newest"]);
            exits.begin(&live, "newest", kind, 0., 0., true, &settle);
            exits.begin(
                &live[..2],
                "middle",
                ExitKind::Dust,
                second_at,
                0.,
                true,
                &settle,
            );
            assert!(!exits.prune(kind.hold_ms(), false, &settle), "{kind:?}");
            assert_eq!(exits.display_count(), 3);
            assert_eq!(
                exits.shift_slots("oldest", kind.hold_ms(), false, &settle),
                0.
            );
            assert!(exits.prune(second_at + DUST_HOLD_MS, false, &settle));
            assert_eq!(exits.display_ids(), ["oldest"]);
            assert_eq!(
                exits.shift_slots("oldest", second_at + DUST_HOLD_MS, false, &settle),
                0.
            );
        }
        // The fallback source ends at 680 ms, before its 374 + 580 ms settle.
        // Keep painting/waking until that last survivor reaches its slot.
        let mut exits = StackExits::default();
        let live = ids(&["a", "b"]);
        exits.begin(&live, "b", ExitKind::DeleteFallback, 0., 0., true, &settle);
        assert!(!exits.prune(680., false, &settle));
        assert!(exits.running(680., false, &settle));
        assert!((exits.next_finish_in_ms(680., &settle).unwrap() - 274.).abs() < 1e-6);
        assert!(exits.prune(954., false, &settle));
        assert_eq!(exits.display_ids(), ["a"]);
        assert!(!exits.running(954., false, &settle));
    }

    #[test]
    fn concurrent_exits_stack_shifts_and_freeze_an_exiting_cards_offset() {
        let settle = settle();
        let mut exits = StackExits::default();
        let live = ids(&["a", "b", "c", "d"]);
        exits.sync(&live);
        exits.begin(&live, "d", ExitKind::Dismiss, 0., 0., true, &settle);
        // "b" has already slid one slot for "d" when it starts to dissolve.
        exits.begin(&live, "b", ExitKind::Dust, 1_100., 0., true, &settle);
        assert_eq!(exits.exiting("b").unwrap().frozen_shift, 1.);
        assert_eq!(exits.shift_slots("b", 5_000., false, &settle), 1.);
        // "a" slides for both holes: dust waits 1.8 s before moving it.
        assert_eq!(exits.shift_slots("a", 2_000., false, &settle), 1.);
        assert_eq!(
            exits.shift_slots("a", 1_100. + 1_800. + 580., false, &settle),
            2.
        );
        // New captures join as the newest card.
        let live = ids(&["a", "c", "e"]);
        exits.sync(&live);
        assert_eq!(exits.display_ids(), ["a", "b", "c", "d", "e"]);
        exits.clear();
        assert_eq!(exits.display_ids(), ["a", "c", "e"]);
    }

    #[test]
    fn reduced_motion_and_clear_all_skip_the_settle() {
        let settle = settle();
        let mut exits = StackExits::default();
        let live = ids(&["a", "b"]);
        exits.begin(&live, "b", ExitKind::Dust, 0., 0., true, &settle);
        assert_eq!(exits.shift_slots("a", 0., true, &settle), 1.);
        assert!(!exits.running(0., true, &settle));
        assert!(exits.prune(0., true, &settle));

        let mut clearing = StackExits::default();
        for (index, id) in live.iter().enumerate() {
            let delay = clear_delay_ms(2, index, false);
            clearing.begin(&live, id, ExitKind::Dismiss, 0., delay, false, &settle);
        }
        assert_eq!(clearing.shift_slots("a", 900., false, &settle), 0.);
        assert_eq!(clearing.exiting("a").unwrap().delay_ms, 36.);
        assert_eq!(clearing.exiting("b").unwrap().delay_ms, 0.);
        assert!(!clearing.prune(1_030., false, &settle));
        assert_eq!(
            clearing.display_ids(),
            ["a", "b"],
            "the staggered far-edge card needs the full viewport for 36 ms longer"
        );
        assert!(clearing.prune(1_066., false, &settle));
        assert!(clearing.is_empty());
    }

    #[test]
    fn sync_follows_reordered_live_cards_and_exits_settle_new_order() {
        let settle = settle();
        let mut exits = StackExits::default();
        exits.sync(&ids(&["a", "b", "c"]));
        // Reorder: move oldest card "a" to the newest slot.
        let reordered = ids(&["b", "c", "a"]);
        exits.sync(&reordered);
        assert_eq!(exits.display_ids(), ["b", "c", "a"]);
        // Closing "a" now slides both "b" and "c" into its vacated slot.
        assert!(exits.begin(&reordered, "a", ExitKind::Dismiss, 0., 0., true, &settle));
        assert_eq!(exits.shift_slots("b", 1_030., false, &settle), 1.);
        assert_eq!(exits.shift_slots("c", 1_030., false, &settle), 1.);
        assert!(exits.prune(1_030., false, &settle));
        assert_eq!(exits.display_ids(), ["b", "c"]);
    }

    #[test]
    fn releasing_a_live_card_during_an_active_exit_keeps_survivors_and_allows_pruning() {
        let settle = settle();
        let mut exits = StackExits::default();
        let live = ids(&["a", "b", "c"]);
        assert!(exits.begin(&live, "c", ExitKind::Dust, 0., 0., true, &settle));
        // Live card "b" is removed immediately while "c" is still dissolving.
        assert!(!exits.release("b", false));
        assert_eq!(exits.display_ids(), ["a", "c"]);
        // "a" stays in view (never jumps negative) and still settles into "c"'s hole.
        assert_eq!(exits.shift_slots("a", 500., false, &settle), 0.);
        assert_eq!(exits.shift_slots("a", 2_380., false, &settle), 1.);
        // When "c" finishes at 2.9 s, it prunes cleanly instead of wedging.
        assert!(exits.prune(DUST_HOLD_MS, false, &settle));
        assert_eq!(exits.display_ids(), ["a"]);
        assert_eq!(exits.shift_slots("a", DUST_HOLD_MS, false, &settle), 0.);
    }

    #[test]
    fn clear_stagger_starts_at_the_bottom_and_caps() {
        assert_eq!(clear_delay_ms(3, 2, false), 0.);
        assert_eq!(clear_delay_ms(3, 0, false), 72.);
        assert_eq!(clear_delay_ms(3, 0, true), 0.);
        assert_eq!(clear_delay_ms(3, 2, true), 72.);
        assert_eq!(clear_delay_ms(12, 0, false), CLEAR_STAGGER_MAX_MS);
        assert_eq!(label_reveal_delay_ms(0), 0.);
        assert_eq!(label_reveal_delay_ms(2), 90.);
        assert_eq!(label_reveal_delay_ms(9), LABEL_REVEAL_STAGGER_MAX_MS);
    }

    #[test]
    fn exit_kinds_match_shipping_holds_and_delays() {
        assert_eq!(ExitKind::Dismiss.hold_ms(), 1_030.);
        assert_eq!(
            Motion::PreviewDismiss
                .resolve(&Shipping)
                .unwrap()
                .duration_ms,
            ExitKind::Dismiss.hold_ms()
        );
        assert_eq!(ExitKind::Dust.settle_delay_ms(), 1_800.);
        assert_eq!(ExitKind::Dust.motion(), None);
        assert_eq!(
            Motion::PreviewDeleteFallback
                .resolve(&Shipping)
                .unwrap()
                .duration_ms,
            ExitKind::DeleteFallback.hold_ms()
        );
        // The dismiss hold is the streak plus the shared settle.
        assert_eq!(
            DISMISS_SETTLE_DELAY_MS + settle().duration_ms,
            ExitKind::Dismiss.hold_ms()
        );
    }

    #[test]
    fn toolbar_enters_on_expand_and_leaves_by_cause() {
        let mut toolbar = StackToolbar::default();
        assert_eq!(toolbar.pose(&Shipping, 0., false), None);
        assert!(toolbar.set(true, ToolbarCause::Expand, 0.));
        let start = toolbar.pose(&Shipping, 100., false).unwrap();
        assert_eq!(start.opacity, 0., "hidden for the first 35 %");
        assert!(!toolbar.interactive(&Shipping, 100., false));
        assert_eq!(
            toolbar.minimize_override(&Shipping, 100., false),
            Some(false)
        );
        assert_eq!(toolbar.pose(&Shipping, 520., false), Some(Pose::REST));
        assert!(toolbar.interactive(&Shipping, 520., false));
        assert_eq!(toolbar.minimize_override(&Shipping, 520., false), None);
        assert!(!toolbar.set(true, ToolbarCause::Other, 600.));

        assert!(toolbar.set(false, ToolbarCause::Collapse, 1_000.));
        assert_eq!(toolbar.motion().unwrap().0, Motion::PreviewToolbarOut);
        let leaving = toolbar.pose(&Shipping, 1_140., false).unwrap();
        assert!(leaving.opacity > 0. && leaving.opacity < 1.);
        assert_eq!(
            toolbar.minimize_override(&Shipping, 1_140., false),
            Some(true)
        );
        assert_eq!(toolbar.pose(&Shipping, 1_280., false), None);

        toolbar.set(true, ToolbarCause::Other, 2_000.);
        assert_eq!(toolbar.pose(&Shipping, 2_000., false), Some(Pose::REST));
        toolbar.set(false, ToolbarCause::Exit, 3_000.);
        assert_eq!(
            toolbar.pose(&Shipping, 3_400., false),
            Some(Pose::REST),
            "the exit holds for 42 %"
        );
        assert_eq!(
            toolbar.minimize_override(&Shipping, 3_400., false),
            Some(false)
        );
        toolbar.set(true, ToolbarCause::Other, 5_000.);
        toolbar.set(false, ToolbarCause::Clear, 6_000.);
        assert_eq!(toolbar.motion().unwrap().0, Motion::PreviewToolbarClear);
        assert_eq!(
            toolbar.minimize_override(&Shipping, 6_050., false),
            Some(false)
        );
        assert_eq!(toolbar.minimize_override(&Shipping, 6_050., true), None);
        assert_eq!(
            toolbar.pose(&Shipping, 6_000., true),
            None,
            "reduced motion"
        );
    }

    #[test]
    fn minimize_morph_crossfades_icon_and_label() {
        let rest = MinimizeMorph {
            width: 0.,
            swap: 0.,
        };
        assert_eq!(rest.icon(), (1., 0., 1.));
        assert_eq!(rest.label(), (0., 4.));
        assert_eq!(rest.width_between(28., 92.), 28.);
        let pill = MinimizeMorph {
            width: 1.,
            swap: 1.,
        };
        assert_eq!(pill.icon(), (0., -8., 0.8));
        assert_eq!(pill.label(), (1., 0.));
        assert_eq!(pill.width_between(28., 92.), 92.);
    }

    #[test]
    fn dust_matches_the_shipping_grid_wave_and_flight() {
        let origin = (delete_origin_x(284., false, false), DELETE_ORIGIN_Y);
        let particles = dust_particles(284., 160., (1440., 900.), origin, 7);
        // 284 / 11 → 26 → capped at 24 columns; 160 / 11 → 15 rows; 360 > 220
        // scales to 18 × 11, the 198 chips of the shipping fixture.
        assert_eq!(particles.len(), 18 * 11);
        assert_eq!(
            particles,
            dust_particles(284., 160., (1440., 900.), origin, 7)
        );
        assert_ne!(
            particles,
            dust_particles(284., 160., (1440., 900.), origin, 8)
        );
        let first = particles[0];
        assert_eq!((first.left, first.top), (DUST_LAYER_PAD, DUST_LAYER_PAD));
        assert!((first.surface_width - 284.).abs() < 1e-9);
        assert!(first.surface_height > 160., "cover crop");
        let near = particles
            .iter()
            .min_by(|a, b| a.delay_ms.total_cmp(&b.delay_ms))
            .unwrap();
        assert!(
            near.source_left < 60. && near.source_top < 40.,
            "front starts at trash"
        );
        for particle in &particles {
            assert!(particle.dy < 0., "ash never falls");
            assert!(particle.delay_ms + particle.duration_ms < DUST_HOLD_MS);
        }
        let rest = dust_visual_at(&first, first.delay_ms);
        assert_eq!((rest.opacity, rest.scale, rest.ash), (1., 1., 0.));
        // A chip breaks off as a sharp piece of the card and turns to ash
        // within a quarter second, well before it fades.
        let ash = |ms: f64| dust_visual_at(&first, first.delay_ms + ms).ash;
        assert!(ash(40.) < 0.1, "still a sharp piece just after it leaves");
        assert!(ash(40.) < ash(120.) && ash(120.) < 1.);
        assert_eq!(ash(260.), 1.);
        assert!(dust_visual_at(&first, first.delay_ms + 260.).opacity > 0.7);
        // Its corners round off as it breaks away, from square at rest.
        let round = |ms: f64| dust_visual_at(&first, first.delay_ms + ms).round;
        assert_eq!(rest.round, 0.);
        assert!(round(40.) < 0.02 && round(120.) > round(40.));
        assert_eq!(round(260.), DUST_ROUND);
        let end = dust_visual_at(&first, first.delay_ms + first.duration_ms);
        assert_eq!(end.opacity, 0.);
        assert!((end.scale - 0.18).abs() < 1e-9);
        assert!((end.dx - first.dx).abs() < 1e-9 && (end.dy - first.dy).abs() < 1e-9);
        assert_eq!(delete_origin_x(284., true, true), 284. - 57.5);
    }

    #[test]
    fn goo_stretches_between_neighbours_then_snaps() {
        let particles = dust_particles(284., 160., (284., 160.), (22.5, 22.5), 7);
        let pairs = dust_neighbours(&particles);
        let (cols, rows) = (18, 11);
        assert_eq!(particles.len(), cols * rows);
        assert_eq!(pairs.len(), (cols - 1) * rows + cols * (rows - 1));
        // Row ends have no right neighbour; the last row has none below.
        assert!(!pairs.iter().any(|p| !p.vertical && p.a % cols == cols - 1));
        assert!(pairs.iter().all(|p| p.b < particles.len()));
        let mut seen = 0;
        for pair in &pairs {
            let (a, b) = (&particles[pair.a], &particles[pair.b]);
            let start = a.delay_ms.min(b.delay_ms);
            assert_eq!(
                dust_bridge_at(&particles, *pair, start),
                None,
                "no neck at rest"
            );
            // A neck forms as the first one breaks off.
            if dust_bridge_at(&particles, *pair, start + 60.).is_some() {
                seen += 1;
            }
            for step in 0..300 {
                let Some(bridge) = dust_bridge_at(&particles, *pair, start + f64::from(step) * 8.)
                else {
                    continue;
                };
                // Never longer than the reach, and turned only a little
                // from its edge's axis.
                let length = if pair.vertical {
                    bridge.height
                } else {
                    bridge.width
                };
                assert!(length < DUST_GOO_REACH + 2. * DUST_GOO_TUCK + 1e-9);
                assert!(bridge.rotate.abs() < 60., "{bridge:?}");
                assert!(bridge.opacity > 0. && bridge.opacity <= 1.);
            }
            // Long gone once both pieces are ash.
            let end = a.delay_ms.max(b.delay_ms) + a.duration_ms.max(b.duration_ms);
            assert_eq!(dust_bridge_at(&particles, *pair, end), None);
        }
        assert!(
            seen > pairs.len() / 2,
            "{seen} of {} pairs neck",
            pairs.len()
        );
        // The neck's strip straddles the shared edge.
        let right = pairs.iter().find(|p| !p.vertical).unwrap();
        let start = particles[right.a].delay_ms.min(particles[right.b].delay_ms);
        let bridge = (1..40)
            .find_map(|i| dust_bridge_at(&particles, *right, start + f64::from(i) * 5.))
            .unwrap();
        let edge = particles[right.b].source_left;
        assert!((bridge.source_left + bridge.source_width / 2. - edge).abs() < 1e-9);
    }

    #[test]
    fn dust_frame_opens_the_clip_then_fades_the_layer() {
        let start = dust_frame(0., false);
        assert_eq!((start.clip_open, start.layer_opacity), (0., 1.));
        let open = dust_frame(0.7 * DUST_CLIP_MS, false);
        assert!((open.clip_open - 1.).abs() < 1e-6 && (open.layer_opacity - 1.).abs() < 1e-6);
        assert!(dust_frame(0.9 * DUST_CLIP_MS, false).layer_opacity.abs() < 1e-6);
        assert_eq!(dust_frame(DUST_CLIP_MS, false).layer_opacity, 0.);
        assert_eq!(dust_frame(0., true).layer_opacity, 0.);
        assert_eq!(delete_frame_opacity(&Shipping, 0., false), 1.);
        assert_eq!(delete_frame_opacity(&Shipping, 500., false), 0.);
    }

    #[test]
    fn exit_catalog_carries_the_shipping_timings() {
        assert_eq!(exit_catalog()["dust"]["settle_delay_ms"], 1_800.);
        assert_eq!(exit_catalog()["delete_origin"]["after_close_x"], 57.5);
    }
}
