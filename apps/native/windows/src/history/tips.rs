//! Tooltips on History's cards, the ones macOS (`HistoryGrid.swift`) and GTK
//! (`history.rs`) give them: "Drag this capture into an editor or another
//! app" on a draggable thumbnail, shipping's `title` on the Restore and Save
//! file buttons (`CardAction::tooltip`), and the trash button's label, which
//! reads "Delete forever" while the second click is armed. They draw with the
//! host's shared glass tooltip (`crate::tooltip::paint`) on one node above
//! the window. Like a `title`, a tooltip waits the system hover delay before
//! it appears (the double-click time, comctl32's `TTDT_INITIAL`), moves at
//! once between anchors while one shows, and hides when the pointer leaves,
//! presses or a key goes down. Fades run on the compositor over `--dur-1`
//! and are instant under reduced motion; the tooltip's 3 px slide is not
//! drawn, as in the screenshot editor.
use super::*;
use crate::tooltip::{self, Align};

pub(super) const TIP_TIMER: usize = 3;

/// The thumbnail's tooltip on macOS and GTK.
pub const DRAG_TIP: &str = "Drag this capture into an editor or another app";

/// Room a tooltip needs under its anchor: the gap, a box of up to three
/// wrapped lines and spare.
const ROOM: f32 = tooltip::GAP + 64.;
/// Half the widest tooltip (`TOOLTIP_MAX_WIDTH`) plus spare.
const HALF: f32 = 100.;

#[derive(Default)]
pub(super) struct Tips {
    /// The tooltip showing (or fading in).
    pub(super) shown: Option<Target>,
    /// The one drawn: `shown`, or the one fading out.
    drawn: Option<Target>,
    /// The copy last drawn, so a label change (Delete arming) redraws.
    label: String,
    /// Waiting out the hover delay.
    pending: Option<Target>,
    /// Pressed or typed over: stays hidden until the pointer leaves it.
    suppressed: Option<Target>,
}

impl History {
    /// A card control's tooltip, `None` where macOS and GTK show none.
    pub fn tip_text(&self, target: Target) -> Option<&'static str> {
        let item = self.item(target.serial()?)?;
        match target {
            // Only while the thumbnail can be dragged out, as on macOS.
            Target::Open(_) => self.enabled(target).then_some(DRAG_TIP),
            Target::Delete(_) if item.confirm.is_some() => Some(item.card.delete_confirm_title),
            Target::Delete(_) => Some(item.card.delete_label),
            Target::Action(_, i) => item.card.actions.get(i)?.tooltip(),
            _ => None,
        }
    }

    /// The anchor's tooltip under the pointer, if it has one.
    fn tip_target(&self) -> Option<Target> {
        self.hover.filter(|&t| self.tip_text(t).is_some())
    }

    /// The pointer or the page moved: follow the hovered control.
    pub(super) fn hover_tip(&mut self) {
        let tip = self.tip_target();
        if tip != self.tips.suppressed {
            self.tips.suppressed = None;
        }
        let tip = tip.filter(|&t| Some(t) != self.tips.suppressed);
        if tip == self.tips.shown.or(self.tips.pending) {
            return;
        }
        self.tips.pending = None;
        self.kill_tip_timer();
        match tip {
            // Moving between anchors while one shows switches at once.
            Some(_) if self.tips.shown.is_some() => self.show_tip(tip),
            Some(_) => {
                self.tips.pending = tip;
                if !self.hwnd.is_invalid() {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIP_TIMER, GetDoubleClickTime(), None);
                    }
                }
            }
            None => self.show_tip(None),
        }
    }

    fn kill_tip_timer(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIP_TIMER);
            }
        }
    }

    /// The hover delay ran out.
    pub(super) fn tip_due(&mut self) {
        self.kill_tip_timer();
        if let Some(tip) = self.tips.pending.take() {
            self.show_tip(Some(tip));
        }
    }

    /// Hide without waiting (a press or a key, like a `title` tooltip).
    pub(super) fn dismiss_tip(&mut self) {
        self.tips.suppressed = self.tips.shown.or(self.tips.pending);
        self.tips.pending = None;
        self.kill_tip_timer();
        if self.tips.shown.is_some() {
            self.show_tip(None);
        }
    }

    /// Show a tooltip at rest (`--select tip-*` renders).
    pub(super) fn settle_tip(&mut self, tip: Target) {
        self.tips.shown = Some(tip);
        self.tips.drawn = Some(tip);
        self.nodes[self.tip_node].opacity = 1.;
        self.place_tip();
    }

    fn show_tip(&mut self, tip: Option<Target>) {
        if tip == self.tips.shown {
            return;
        }
        self.tips.shown = tip;
        if tip.is_some() {
            self.tips.drawn = tip;
            self.nodes[self.tip_node].dirty = true;
            self.place_tip();
        }
        self.animate(
            self.tip_node,
            Prop::Opacity,
            f32::from(tip.is_some()),
            "dur-1",
        );
        self.need = true;
    }

    /// Where a tooltip may sit: under its anchor, or above it when the
    /// window has no room below.
    fn tip_bounds(&self, anchor: Rect) -> Rect {
        let left = (anchor.x + anchor.w / 2. - HALF).clamp(0., (self.w - HALF * 2.).max(0.));
        let right = (left + HALF * 2.).min(self.w);
        let below = anchor.y + anchor.h;
        let (top, bottom) = if below + ROOM <= self.h {
            (below, below + ROOM)
        } else {
            ((anchor.y - ROOM).max(0.), anchor.y - tooltip::GAP)
        };
        Rect::new(left, top, (right - left).max(0.), (bottom - top).max(0.))
    }

    /// Put the tooltip node over the drawn tooltip's area (it follows
    /// scrolling and relayout), redraw a changed label, or hide it when its
    /// card went away.
    pub(super) fn place_tip(&mut self) {
        let Some(tip) = self.tips.drawn else {
            return;
        };
        let node = self.tip_node;
        let label = self.tip_text(tip).filter(|_| self.target_exists(tip));
        let Some(label) = label else {
            self.tips = Tips::default();
            self.kill_tip_timer();
            if self.nodes[node].visible {
                self.nodes[node].visible = false;
                self.nodes[node].props = true;
            }
            return;
        };
        if self.tips.label != label {
            self.tips.label = label.into();
            self.nodes[node].dirty = true;
        }
        let r = self.tip_bounds(self.target_rect(tip));
        self.set_rect(node, r);
        if !self.nodes[node].visible {
            self.nodes[node].visible = true;
            self.nodes[node].props = true;
        }
    }

    /// Draw the tooltip in its node's coordinates.
    pub(super) fn draw_tip(&self, dc: &ID2D1DeviceContext, (w, h): (f32, f32)) -> Result<()> {
        let Some(tip) = self.tips.drawn else {
            return Ok(());
        };
        let origin = self.nodes[self.tip_node].rect;
        let anchor = self.target_rect(tip);
        tooltip::paint(
            dc,
            &self.g,
            &self.t,
            &self.tips.label,
            rect(
                anchor.x - origin.x,
                anchor.y - origin.y,
                anchor.x - origin.x + anchor.w,
                anchor.y - origin.y + anchor.h,
            ),
            Align::Center,
            tooltip::GAP,
            rect(0., 0., w, h),
            1.,
        )
    }
}
