//! The quick bar over a selected image, shape or drawing under Select
//! (`captures_app::editor_chrome::layer_quick_bar`): Rotate left / right,
//! Flip horizontal / vertical (images), then Opacity. The text quick bar's
//! card and buttons; every control sends the same [`Edit::Layer`] the layer
//! card sends, so undo and the inspector stay in step.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use captures_app::editor::{Element, ImageTransform, LayerEdit};
use captures_app::editor_chrome::{layer_quick_bar as bar, text_format, text_quick_bar};
use gtk::prelude::*;

use super::inspector::Edit;
use crate::widgets::Icon;

type Send = Rc<RefCell<Option<Box<dyn Fn(Edit)>>>>;

/// What the bar acts on: an image turns and flips its pixels; a shape or
/// drawing turns by its rotation.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Image,
    Rotation(f64),
}

pub(super) struct LayerQuickBar {
    pub(super) root: gtk::Box,
    flip_horizontal: gtk::Button,
    flip_vertical: gtk::Button,
    opacity: gtk::Scale,
    dragging: Rc<Cell<bool>>,
    readout: gtk::Label,
    target: Rc<Cell<Option<Target>>>,
    /// Quiet while `sync` sets the slider.
    syncing: Rc<Cell<bool>>,
    send: Send,
}

fn button(icon_name: &str, name: &str) -> gtk::Button {
    let icon = Icon::new(icon_name, text_format::ICON as i32).with_stroke(1.8);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    let button = gtk::Button::new();
    button.add_css_class("format-button");
    button.add_css_class("quick-bar-button");
    button.set_child(Some(&icon));
    let control = text_quick_bar::CONTROL as i32;
    button.set_size_request(control, control);
    button.set_tooltip_text(Some(name));
    button.update_property(&[gtk::accessible::Property::Label(name)]);
    button
}

fn emit(send: &Send, edit: LayerEdit, live: Option<&'static str>) {
    if let Some(send) = send.borrow().as_ref() {
        send(Edit::Layer { edit, live });
    }
}

impl LayerQuickBar {
    pub(super) fn new() -> Self {
        let card = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        // The text bar's card styling.
        card.add_css_class("editor-text-quick-bar");
        card.set_accessible_role(gtk::AccessibleRole::Group);
        card.update_property(&[gtk::accessible::Property::Label(bar::LABEL)]);
        card.set_halign(gtk::Align::Start);
        card.set_valign(gtk::Align::Start);
        card.set_visible(false);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, text_quick_bar::GAP as i32);
        let padding = text_quick_bar::PADDING as i32;
        row.set_margin_top(padding);
        row.set_margin_bottom(padding);
        row.set_margin_start(padding);
        row.set_margin_end(padding + 4);
        card.append(&row);
        let send: Send = Rc::default();
        let target: Rc<Cell<Option<Target>>> = Rc::default();

        for (icon, name, clockwise) in [
            ("rotate-counterclockwise", bar::ROTATE_LEFT, false),
            ("rotate-clockwise", bar::ROTATE_RIGHT, true),
        ] {
            let turn = button(icon, name);
            let (send, target) = (send.clone(), target.clone());
            turn.connect_clicked(move |_| {
                let edit = match target.get() {
                    Some(Target::Image) => LayerEdit::ImageTransform {
                        transform: if clockwise {
                            ImageTransform::RotateClockwise
                        } else {
                            ImageTransform::RotateCounterclockwise
                        },
                    },
                    Some(Target::Rotation(radians)) => LayerEdit::Rotate {
                        radians: bar::quarter_turn(radians, clockwise),
                    },
                    None => return,
                };
                emit(&send, edit, None);
            });
            row.append(&turn);
        }
        let flip = |icon: &str, name: &str, transform: ImageTransform| {
            let flip = button(icon, name);
            let (send, target) = (send.clone(), target.clone());
            flip.connect_clicked(move |_| {
                if target.get() == Some(Target::Image) {
                    emit(&send, LayerEdit::ImageTransform { transform }, None);
                }
            });
            row.append(&flip);
            flip
        };
        let flip_horizontal = flip(
            "flip-horizontal",
            bar::FLIP_HORIZONTAL,
            ImageTransform::FlipHorizontal,
        );
        let flip_vertical = flip(
            "flip-vertical",
            bar::FLIP_VERTICAL,
            ImageTransform::FlipVertical,
        );

        let separator = gtk::Separator::new(gtk::Orientation::Vertical);
        separator.add_css_class("quick-bar-separator");
        separator.set_margin_top(text_quick_bar::GAP as i32);
        separator.set_margin_bottom(text_quick_bar::GAP as i32);
        separator.set_margin_end(4);
        row.append(&separator);

        let opacity = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0., 100., 1.);
        opacity.add_css_class("range-slider");
        opacity.set_draw_value(false);
        opacity.set_round_digits(0);
        opacity.set_valign(gtk::Align::Center);
        opacity.set_size_request(bar::OPACITY_WIDTH as i32, -1);
        opacity.set_tooltip_text(Some(bar::OPACITY));
        opacity.update_property(&[gtk::accessible::Property::Label(bar::OPACITY)]);
        let readout = gtk::Label::new(Some("100%"));
        readout.add_css_class("quick-bar-size");
        readout.set_xalign(1.);
        readout.set_size_request(bar::READOUT_WIDTH as i32, -1);
        let syncing: Rc<Cell<bool>> = Rc::default();
        {
            let (send, syncing, readout) = (send.clone(), syncing.clone(), readout.clone());
            opacity.connect_value_changed(move |scale| {
                let value = scale.value().round();
                let text = format!("{value}%");
                readout.set_label(&text);
                scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
                if !syncing.get() {
                    // The layer card's live key: one drag is one undo step.
                    emit(
                        &send,
                        LayerEdit::Opacity { opacity: value },
                        Some("layer-opacity"),
                    );
                }
            });
        }
        let dragging = Rc::new(Cell::new(false));
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let d = dragging.clone();
        click.connect_pressed(move |_, _, _, _| d.set(true));
        let d = dragging.clone();
        click.connect_released(move |_, _, _, _| d.set(false));
        let d = dragging.clone();
        click.connect_stopped(move |_| d.set(false));
        opacity.add_controller(click);
        row.append(&opacity);
        row.append(&readout);
        LayerQuickBar {
            root: card,
            flip_horizontal,
            flip_vertical,
            opacity,
            dragging,
            readout,
            target,
            syncing,
            send,
        }
    }

    pub(super) fn connect(&self, send: impl Fn(Edit) + 'static) {
        *self.send.borrow_mut() = Some(Box::new(send));
    }

    /// Show `element`'s opacity, and Flip only for images.
    pub(super) fn sync(&self, element: &Element) {
        let image = matches!(element, Element::Image(_));
        self.target.set(Some(if image {
            Target::Image
        } else {
            Target::Rotation(element.base().rotation())
        }));
        self.flip_horizontal.set_visible(image);
        self.flip_vertical.set_visible(image);
        let opacity = element.base().opacity;
        if !self.dragging.get() && (self.opacity.value() - opacity).abs() > 0.5 {
            self.syncing.set(true);
            self.opacity.set_value(opacity);
            self.syncing.set(false);
        }
        if !self.dragging.get() {
            self.readout.set_label(&format!("{}%", opacity.round()));
        }
    }

    /// The bar's natural size, for placing it.
    pub(super) fn size(&self) -> (i32, i32) {
        let (_, natural) = self.root.preferred_size();
        (natural.width(), natural.height())
    }
}
