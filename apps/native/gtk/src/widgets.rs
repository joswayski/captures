//! Small Captures widgets: shipping SVG icons stroked from
//! `captures_app::icons`, a max-width column (`max-width` in CSS), and a
//! contain-fit thumbnail that draws one GPU texture.
use std::cell::Cell;

use gtk::glib;
use gtk::graphene;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

mod icon_imp {
    use super::*;

    #[derive(Default)]
    pub struct Icon {
        pub name: std::cell::RefCell<String>,
        pub side: Cell<i32>,
        pub stroke: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Icon {
        const NAME: &'static str = "CapturesIcon";
        type Type = super::Icon;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Presentation);
            klass.set_css_name("captures-icon");
        }
    }

    impl ObjectImpl for Icon {}

    impl WidgetImpl for Icon {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let side = self.side.get();
            (side, side, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(polylines) = captures_app::icons::polylines_cached(&self.name.borrow()) else {
                return;
            };
            let widget = self.obj();
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            let cr = snapshot.append_cairo(&graphene::Rect::new(0., 0., w, h));
            #[allow(deprecated)] // `gtk_widget_get_color` needs GTK 4.10.
            let color = widget.style_context().color();
            cr.set_source_rgba(
                color.red().into(),
                color.green().into(),
                color.blue().into(),
                color.alpha().into(),
            );
            let scale = f64::from(self.side.get()) / 24.;
            cr.translate(
                f64::from(w - self.side.get() as f32) / 2.,
                f64::from(h - self.side.get() as f32) / 2.,
            );
            cr.scale(scale, scale);
            cr.set_line_width(self.stroke.get());
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_line_join(gtk::cairo::LineJoin::Round);
            // Shipping `.capture-icon-spark`: `capture`'s last path is filled,
            // unlike the viewfinder corners (as AppKit and Win32 draw it).
            let filled = (self.name.borrow().as_str() == "capture")
                .then(|| polylines.len().saturating_sub(1));
            let trace = |line: &[[f32; 2]]| {
                let mut points = line.iter();
                if let Some(first) = points.next() {
                    cr.move_to(first[0].into(), first[1].into());
                    for point in points {
                        cr.line_to(point[0].into(), point[1].into());
                    }
                }
            };
            for (index, line) in polylines.iter().enumerate() {
                if Some(index) != filled {
                    trace(line);
                }
            }
            let _ = cr.stroke();
            if let Some(index) = filled {
                trace(&polylines[index]);
                cr.close_path();
                let _ = cr.fill();
            }
        }
    }
}

glib::wrapper! {
    /// A stroked shipping icon in the widget's CSS `color`.
    pub struct Icon(ObjectSubclass<icon_imp::Icon>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Icon {
    pub fn new(name: &str, side: i32) -> Self {
        let icon: Self = glib::Object::new();
        *icon.imp().name.borrow_mut() = name.to_owned();
        icon.imp().side.set(side);
        icon.imp().stroke.set(1.8);
        icon
    }

    /// Stroke width in the icon's 24-unit space.
    pub fn with_stroke(self, stroke: f64) -> Self {
        self.imp().stroke.set(stroke);
        self
    }

    pub fn set_name(&self, name: &str) {
        if *self.imp().name.borrow() != name {
            *self.imp().name.borrow_mut() = name.to_owned();
            self.queue_draw();
        }
    }
}

mod clamp_imp {
    use super::*;

    #[derive(Default)]
    pub struct MaxWidth {
        pub max: Cell<i32>,
        pub center: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MaxWidth {
        const NAME: &'static str = "CapturesMaxWidth";
        type Type = super::MaxWidth;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            // Layout only: AT-SPI shows a plain group, not the type name.
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for MaxWidth {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl MaxWidth {
        pub fn limit(&self, child: &gtk::Widget) -> i32 {
            match self.max.get() {
                super::MaxWidth::NATURAL => child.measure(gtk::Orientation::Horizontal, -1).1,
                max => max,
            }
        }
    }

    impl WidgetImpl for MaxWidth {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else {
                return (0, 0, -1, -1);
            };
            let max = self.limit(&child);
            if orientation == gtk::Orientation::Horizontal {
                let (min, natural, _, _) = child.measure(orientation, for_size);
                (min, natural.min(max).max(min), -1, -1)
            } else {
                let width = if for_size < 0 { max } else { for_size.min(max) };
                let (min, natural, _, _) = child.measure(orientation, width);
                (min, natural, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                // Shipping's `max-width` column stays at the start edge, or
                // centers with `margin: 0 auto`.
                let inner = width.min(self.limit(&child));
                let x = if self.center.get() {
                    (width - inner) / 2
                } else {
                    0
                };
                let at = gtk::gsk::Transform::new().translate(&graphene::Point::new(x as f32, 0.));
                child.allocate(inner, height, baseline, Some(at));
            }
        }
    }
}

glib::wrapper! {
    /// One child laid out no wider than `max` pixels, start-aligned.
    pub struct MaxWidth(ObjectSubclass<clamp_imp::MaxWidth>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MaxWidth {
    /// Cap at the child's own natural width, such as a wrapping label's
    /// `max-width-chars`, which GTK otherwise ignores once the label is
    /// allocated more.
    pub const NATURAL: i32 = -1;
    /// No cap: the child takes the whole allocation.
    pub const UNBOUNDED: i32 = i32::MAX;

    pub fn new(child: &impl IsA<gtk::Widget>, max: i32) -> Self {
        let widget: Self = glib::Object::new();
        widget.imp().max.set(max);
        child.set_parent(&widget);
        widget
    }

    pub fn set_max(&self, max: i32) {
        if self.imp().max.replace(max) != max {
            self.queue_resize();
        }
    }

    /// Like [`MaxWidth::new`], centered (`margin: 0 auto`).
    pub fn centered(child: &impl IsA<gtk::Widget>, max: i32) -> Self {
        let widget = Self::new(child, max);
        widget.imp().center.set(true);
        widget
    }
}

mod split_imp {
    use super::*;

    #[derive(Default)]
    pub struct SplitColumn {
        pub top_min: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SplitColumn {
        const NAME: &'static str = "CapturesSplitColumn";
        type Type = super::SplitColumn;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for SplitColumn {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for SplitColumn {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (mut min, mut natural) = (0, 0);
            let mut child = self.obj().first_child();
            while let Some(c) = child {
                let (cmin, cnat, _, _) = c.measure(orientation, for_size);
                if orientation == gtk::Orientation::Horizontal {
                    min = min.max(cmin);
                    natural = natural.max(cnat);
                } else {
                    min += cmin;
                    natural += cnat;
                }
                child = c.next_sibling();
            }
            if orientation == gtk::Orientation::Vertical {
                min = min.max(self.top_min.get());
            }
            (min, natural.max(min), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let Some(top) = self.obj().first_child() else {
                return;
            };
            // `minmax(top_min, 40%) minmax(0, 1fr)`.
            let top_height = ((f64::from(height) * 0.4).round() as i32)
                .max(self.top_min.get())
                .max(top.measure(gtk::Orientation::Vertical, width).0)
                .min(height);
            top.allocate(width, top_height, -1, None);
            if let Some(bottom) = top.next_sibling() {
                let rest =
                    (height - top_height).max(bottom.measure(gtk::Orientation::Vertical, width).0);
                let at = gtk::gsk::Transform::new()
                    .translate(&graphene::Point::new(0., top_height as f32));
                bottom.allocate(width, rest, -1, Some(at));
            }
        }
    }
}

glib::wrapper! {
    /// Two children stacked: the first takes 40% of the height (at least
    /// `top_min`), the second the rest, as a two-row CSS grid.
    pub struct SplitColumn(ObjectSubclass<split_imp::SplitColumn>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SplitColumn {
    pub fn new(top: &impl IsA<gtk::Widget>, bottom: &impl IsA<gtk::Widget>, top_min: i32) -> Self {
        let widget: Self = glib::Object::new();
        widget.imp().top_min.set(top_min);
        top.set_parent(&widget);
        bottom.set_parent(&widget);
        widget
    }
}

mod thumbnail_imp {
    use super::*;

    #[derive(Default)]
    pub struct Thumbnail {
        pub texture: std::cell::RefCell<Option<gtk::gdk::Texture>>,
        pub cover: std::cell::Cell<bool>,
        /// Fill the width at the image's aspect and clip the rest.
        pub fill_width: std::cell::Cell<bool>,
        pub dimmed: std::cell::Cell<bool>,
        /// Collapsed-pile media blur (`blur(…px)`, no dimming).
        pub blur: std::cell::Cell<f32>,
        /// The baked filtered image: (blur radius, brightness, texture),
        /// built once per texture and filter.
        pub dimmed_texture: std::cell::RefCell<Option<(f32, f32, gtk::gdk::Texture)>>,
        /// A Close streak: horizontal stretch and the stepped motion blur
        /// (`None` keeps the base look), over the hover look or not.
        pub streak: std::cell::Cell<Option<super::Streak>>,
        /// Baked streak steps by index, for the current base look.
        pub streak_textures: std::cell::RefCell<Vec<(usize, gtk::gdk::Texture)>>,
        /// A control over the image with `backdrop-filter: blur(12px)`.
        pub frost: std::cell::RefCell<Option<glib::WeakRef<gtk::Widget>>>,
        /// The blurred backdrop under it: (drawn image rect, baked region, texture).
        pub frost_texture:
            std::cell::RefCell<Option<(graphene::Rect, graphene::Rect, gtk::gdk::Texture)>>,
        /// A dragged mini preview's media (`preview_drag_style::CardPose`).
        pub media: std::cell::Cell<Option<super::MediaPose>>,
        /// The image at the drag styles' full frost, baked once per texture.
        pub frosted: std::cell::RefCell<Option<gtk::gdk::Texture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Thumbnail {
        const NAME: &'static str = "CapturesThumbnail";
        type Type = super::Thumbnail;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Img);
            klass.set_css_name("captures-thumbnail");
        }
    }

    impl ObjectImpl for Thumbnail {}

    impl WidgetImpl for Thumbnail {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            if let Some(media) = self.media.get() {
                widget.draw_media(snapshot, media);
                return;
            }
            let Some((texture, mut rect)) = widget.drawn() else {
                return;
            };
            let cover = self.cover.get() || self.fill_width.get();
            let texture = match self.streak.get() {
                Some(streak) => {
                    // Stretch about the centre, inside the card's clip.
                    let width = rect.width() * streak.scale_x;
                    rect = graphene::Rect::new(
                        rect.x() - (width - rect.width()) / 2.,
                        rect.y(),
                        width,
                        rect.height(),
                    );
                    match streak.step {
                        Some(step) => widget.streak_texture(step).unwrap_or(texture),
                        None => texture,
                    }
                }
                None => texture,
            };
            if cover {
                snapshot.push_clip(&graphene::Rect::new(0., 0., w, h));
            }
            snapshot.append_texture(&texture, &rect);
            if self.streak.get().is_none() {
                widget.draw_frost(snapshot, &texture, &rect);
            }
            if cover {
                snapshot.pop();
            }
        }
    }
}

/// Shipping's `backdrop-filter: blur(12px)`.
const FROST_BLUR: f32 = 12.;

impl Thumbnail {
    /// Blur the image under `chip` (a sibling overlay), as shipping's History
    /// delete button frosts what it covers. Over a uniform background the
    /// blurred image composited on that background is the blurred backdrop,
    /// so only the image is blurred; once per texture and chip position.
    pub fn set_frost(&self, chip: Option<&impl IsA<gtk::Widget>>) {
        *self.imp().frost.borrow_mut() = chip.map(|chip| chip.as_ref().downgrade());
        self.imp().frost_texture.borrow_mut().take();
        self.queue_draw();
    }

    fn draw_frost(
        &self,
        snapshot: &gtk::Snapshot,
        texture: &gtk::gdk::Texture,
        drawn: &graphene::Rect,
    ) {
        let imp = self.imp();
        let Some(chip) = imp.frost.borrow().as_ref().and_then(glib::WeakRef::upgrade) else {
            return;
        };
        if !chip.is_visible() {
            return;
        }
        let Some(bounds) = chip.compute_bounds(self) else {
            return;
        };
        // The baked region: the chip plus three standard deviations.
        let margin = 3. * FROST_BLUR;
        let region = graphene::Rect::new(
            (bounds.x() - margin).floor(),
            (bounds.y() - margin).floor(),
            (bounds.width() + 2. * margin).ceil(),
            (bounds.height() + 2. * margin).ceil(),
        );
        let cached = imp
            .frost_texture
            .borrow()
            .as_ref()
            .filter(|(on, at, _)| on == drawn && at == &region)
            .map(|(_, _, baked)| baked.clone());
        let baked = match cached {
            Some(baked) => baked,
            None => {
                let Some(baked) = frost_backdrop(texture, drawn, &region, self.scale_factor())
                else {
                    return;
                };
                *imp.frost_texture.borrow_mut() = Some((*drawn, region, baked.clone()));
                baked
            }
        };
        let r = bounds.width().min(bounds.height()) / 2.;
        let radius = graphene::Size::new(r, r);
        snapshot.push_rounded_clip(&gtk::gsk::RoundedRect::new(
            bounds, radius, radius, radius, radius,
        ));
        snapshot.append_texture(&baked, &region);
        snapshot.pop();
    }

    /// The texture as drawn now (plain, or the baked hover / pile filter)
    /// and where it lands in the widget, before any clip.
    pub fn drawn(&self) -> Option<(gtk::gdk::Texture, graphene::Rect)> {
        self.imp().drawn()
    }

    fn streak_texture(&self, step: usize) -> Option<gtk::gdk::Texture> {
        let imp = self.imp();
        if let Some((_, baked)) = imp
            .streak_textures
            .borrow()
            .iter()
            .find(|(index, _)| *index == step)
        {
            return Some(baked.clone());
        }
        let streak = imp.streak.get()?;
        let (base, _) = imp.drawn_with(streak.keep_look)?;
        let scale = imp.texture_scale().unwrap_or(1.);
        let sigma = STREAK_BLURS[step] / scale;
        let baked = dim_and_blur(&base, sigma, 1., false);
        imp.streak_textures.borrow_mut().push((step, baked.clone()));
        Some(baked)
    }
}

mod thumbnail_draw {
    use super::*;
    use captures_app::preview_chrome;

    impl thumbnail_imp::Thumbnail {
        /// Texture pixels per logical pixel's inverse: the draw scale.
        pub fn texture_scale(&self) -> Option<f32> {
            let texture = self.texture.borrow().clone()?;
            let widget = self.obj();
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            let (tw, th) = (texture.width() as f32, texture.height() as f32);
            if w <= 0. || h <= 0. || tw <= 0. || th <= 0. {
                return None;
            }
            Some(if self.fill_width.get() {
                w / tw
            } else if self.cover.get() {
                (w / tw).max(h / th)
            } else {
                (w / tw).min(h / th)
            })
        }

        pub fn drawn(&self) -> Option<(gtk::gdk::Texture, graphene::Rect)> {
            self.drawn_with(true)
        }

        /// The hover look's baked image (shared with [`Self::drawn_with`]'s
        /// cache, which holds it while the pile is expanded).
        pub fn hover_texture(&self, texture: &gtk::gdk::Texture, scale: f32) -> gtk::gdk::Texture {
            let sigma = preview_chrome::HOVER_MEDIA_BLUR as f32
                / (scale * preview_chrome::HOVER_MEDIA_SCALE as f32);
            let brightness = preview_chrome::HOVER_MEDIA_BRIGHTNESS as f32;
            let mut cached = self.dimmed_texture.borrow_mut();
            if let Some((radius, light, baked)) = cached.as_ref()
                && *radius == sigma
                && *light == brightness
            {
                return baked.clone();
            }
            let baked = super::dim_and_blur(texture, sigma, brightness, true);
            *cached = Some((sigma, brightness, baked.clone()));
            baked
        }

        /// `hover`: false draws the plain image even while dimmed (a Close
        /// streak leaves the locked hover look at its first step).
        pub fn drawn_with(&self, hover: bool) -> Option<(gtk::gdk::Texture, graphene::Rect)> {
            let texture = self.texture.borrow().clone()?;
            // `object-fit: contain` or `cover`, centered.
            let scale = self.texture_scale()?;
            let widget = self.obj();
            let (w, h) = (widget.width() as f32, widget.height() as f32);
            let (tw, th) = (texture.width() as f32, texture.height() as f32);
            // Mini-preview hover: `blur(2px) brightness(.5)` and `scale(1.015)`.
            let dimmed = self.dimmed.get();
            let scale = if dimmed {
                scale * preview_chrome::HOVER_MEDIA_SCALE as f32
            } else {
                scale
            };
            let (dw, dh) = (tw * scale, th * scale);
            // The blurred, dimmed image is baked once and then drawn as a
            // plain texture: the Cairo renderer blurs only the damaged clip,
            // which left seams wherever the hover controls repainted.
            let dimmed = dimmed && hover;
            let filter = if dimmed {
                Some((
                    preview_chrome::HOVER_MEDIA_BLUR as f32,
                    preview_chrome::HOVER_MEDIA_BRIGHTNESS as f32,
                ))
            } else if self.blur.get() > 0. {
                Some((self.blur.get(), 1.))
            } else {
                None
            };
            let texture = if let Some((blur, brightness)) = filter {
                let sigma = blur / scale;
                let mut cached = self.dimmed_texture.borrow_mut();
                match cached.as_ref() {
                    Some((radius, light, baked)) if *radius == sigma && *light == brightness => {
                        baked.clone()
                    }
                    _ => {
                        let baked = super::dim_and_blur(&texture, sigma, brightness, true);
                        *cached = Some((sigma, brightness, baked.clone()));
                        baked
                    }
                }
            } else {
                texture
            };
            // Shipping History grows the image box to the image and clips it at
            // the bottom; a shorter image stays centered.
            let y = if self.fill_width.get() && dh > h {
                0.
            } else {
                (h - dh) / 2.
            };
            Some((texture, graphene::Rect::new((w - dw) / 2., y, dw, dh)))
        }
    }
}

/// Shipping's stepped Close streak blurs (`#thumbnail-motion-blur-a/b/c`
/// `stdDeviation` on x), as the wgpu workbench's `STREAK_BLURS`.
const STREAK_BLURS: [f32; 3] = [3.5, 8., 14.];

/// The streak step `blur` (the `PreviewDismissStreak` pose's blur) shows:
/// each `url()` filter swaps in at its keyframe midpoint, as CSS does for
/// filters it cannot interpolate.
pub fn streak_step(blur: f64) -> Option<usize> {
    let mut previous = captures_app::preview_chrome::HOVER_MEDIA_BLUR as f32;
    let mut step = None;
    for (index, &sigma) in STREAK_BLURS.iter().enumerate() {
        if blur as f32 >= (previous + sigma) / 2. {
            step = Some(index);
        }
        previous = sigma;
    }
    step
}

/// The media's radius at full frost, which [`Thumbnail::set_media`] bakes.
const MEDIA_FROST: f32 = captures_app::preview_drag_style::FROST_BLUR as f32;

/// How a dragged mini preview draws its media
/// (`preview_drag_style::CardPose`'s media fields).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaPose {
    /// Gaussian radius in points, up to `preview_drag_style::FROST_BLUR`.
    pub blur: f32,
    pub opacity: f32,
    /// About the media's centre, inside the widget's clip.
    pub scale: f32,
    /// How much of the hover look (blurred and dimmed) is left, 0…1.
    pub hover: f32,
}

/// A Close or Clear all streak frame on a [`Thumbnail`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Streak {
    pub scale_x: f32,
    pub step: Option<usize>,
    /// Clear all keeps the card's look under every step; Close drops the
    /// locked hover look from the first step.
    pub keep_look: bool,
}

glib::wrapper! {
    /// A texture drawn `object-fit: contain`. Swapping the texture redraws
    /// only this widget; the image is never re-decoded to repaint.
    pub struct Thumbnail(ObjectSubclass<thumbnail_imp::Thumbnail>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Thumbnail {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Thumbnail {
    pub fn has_texture(&self) -> bool {
        self.imp().texture.borrow().is_some()
    }

    /// The source texture's pixel size.
    pub fn texture_size(&self) -> Option<(f64, f64)> {
        let texture = self.imp().texture.borrow().clone()?;
        Some((f64::from(texture.width()), f64::from(texture.height())))
    }

    /// A collapsed pile's rear-card media blur in logical pixels (0: none).
    pub fn set_blur(&self, blur: f32) {
        let imp = self.imp();
        if imp.blur.replace(blur) != blur {
            if blur <= 0. && !imp.dimmed.get() && imp.media.get().is_none() {
                imp.dimmed_texture.borrow_mut().take();
            }
            self.queue_draw();
        }
    }

    pub fn set_dimmed(&self, dimmed: bool) {
        let imp = self.imp();
        if imp.dimmed.replace(dimmed) != dimmed {
            if !dimmed && imp.blur.get() <= 0. && imp.media.get().is_none() {
                imp.dimmed_texture.borrow_mut().take();
            }
            self.queue_draw();
        }
    }

    /// Shipping History's `<img width: 100%>`: the image's height follows its
    /// aspect (the percentage height does not resolve), and the frame clips
    /// what overflows at the bottom.
    pub fn set_fill_width(&self, on: bool) {
        self.imp().fill_width.set(on);
        self.queue_draw();
    }

    /// Fill the widget (`object-fit: cover`) instead of fitting inside it.
    pub fn set_cover(&self, cover: bool) {
        self.imp().cover.set(cover);
        self.queue_draw();
    }

    pub fn set_texture(&self, texture: Option<gtk::gdk::Texture>) {
        *self.imp().texture.borrow_mut() = texture;
        self.imp().frost_texture.borrow_mut().take();
        self.imp().dimmed_texture.borrow_mut().take();
        self.imp().frosted.borrow_mut().take();
        self.imp().streak_textures.borrow_mut().clear();
        self.queue_draw();
    }

    pub fn has_media(&self) -> bool {
        self.imp().media.get().is_some()
    }

    /// Draw the media under a dragged mini preview's pose (`None`: as usual).
    pub fn set_media(&self, media: Option<MediaPose>) {
        let imp = self.imp();
        if imp.media.replace(media) != media {
            if media.is_none() {
                imp.frosted.borrow_mut().take();
                if !imp.dimmed.get() && imp.blur.get() <= 0. {
                    imp.dimmed_texture.borrow_mut().take();
                }
            }
            self.queue_draw();
        }
    }

    /// The media under its drag pose. The frost is one blurred texture,
    /// baked once per image and cross-faded in as the radius grows, so no
    /// frame blurs anything; the hover look fades out the same way.
    fn draw_media(&self, snapshot: &gtk::Snapshot, media: MediaPose) {
        let imp = self.imp();
        let Some(texture) = imp.texture.borrow().clone() else {
            return;
        };
        let Some(scale) = imp.texture_scale() else {
            return;
        };
        if media.opacity <= 0. {
            return;
        }
        let (w, h) = (self.width() as f32, self.height() as f32);
        let (tw, th) = (texture.width() as f32, texture.height() as f32);
        let at = |extra: f32| {
            let (dw, dh) = (tw * scale * extra, th * scale * extra);
            graphene::Rect::new((w - dw) / 2., (h - dh) / 2., dw, dh)
        };
        snapshot.push_clip(&graphene::Rect::new(0., 0., w, h));
        snapshot.push_opacity(f64::from(media.opacity.min(1.)));
        let hover = media.hover.clamp(0., 1.);
        let base = |snapshot: &gtk::Snapshot| {
            if hover > 0. {
                let dimmed = imp.hover_texture(&texture, scale);
                snapshot.push_cross_fade(f64::from(hover));
                snapshot.append_texture(&texture, &at(media.scale));
                snapshot.pop();
                let grown = media.scale * captures_app::preview_chrome::HOVER_MEDIA_SCALE as f32;
                snapshot.append_texture(&dimmed, &at(grown));
                snapshot.pop();
            } else {
                snapshot.append_texture(&texture, &at(media.scale));
            }
        };
        let frost = (media.blur / MEDIA_FROST).clamp(0., 1.);
        if frost > 0. {
            let frosted = imp.frosted.borrow().clone();
            let frosted = frosted.unwrap_or_else(|| {
                let baked = dim_and_blur(&texture, MEDIA_FROST / scale, 1., true);
                *imp.frosted.borrow_mut() = Some(baked.clone());
                baked
            });
            snapshot.push_cross_fade(f64::from(frost));
            base(snapshot);
            snapshot.pop();
            snapshot.append_texture(&frosted, &at(media.scale));
            snapshot.pop();
        } else {
            base(snapshot);
        }
        snapshot.pop();
        snapshot.pop();
    }

    pub fn set_streak(&self, streak: Option<Streak>) {
        let imp = self.imp();
        let old = imp.streak.replace(streak);
        if streak.is_none() || old.map(|s| s.keep_look) != streak.map(|s| s.keep_look) {
            imp.streak_textures.borrow_mut().clear();
        }
        if old != streak {
            self.queue_draw();
        }
    }
}

/// Shipping's hover media filter, `blur(σ) brightness(b)`, baked into a new
/// texture: three box passes approximate the Gaussian (σ in texture pixels).
/// Without `vertical` it blurs along rows only (the Close streak).
/// The image's pixels under `region` (widget points) at device scale,
/// transparent where the image does not reach, blurred by [`FROST_BLUR`].
fn frost_backdrop(
    texture: &gtk::gdk::Texture,
    drawn: &graphene::Rect,
    region: &graphene::Rect,
    scale: i32,
) -> Option<gtk::gdk::Texture> {
    let scale = scale.max(1) as f32;
    let (width, height) = (
        (region.width() * scale) as usize,
        (region.height() * scale) as usize,
    );
    let (tw, th) = (texture.width() as usize, texture.height() as usize);
    if width == 0 || height == 0 || tw == 0 || th == 0 || drawn.width() <= 0. {
        return None;
    }
    let mut source = vec![0u8; tw * th * 4];
    texture.download(&mut source, tw * 4);
    // Nearest sampling is plenty under a 12 px blur.
    let per_point = tw as f32 / drawn.width();
    let mut pixels = vec![0u8; width * height * 4];
    for y in 0..height {
        let py = region.y() + (y as f32 + 0.5) / scale;
        let ty = ((py - drawn.y()) * per_point).floor();
        if ty < 0. || ty >= th as f32 {
            continue;
        }
        for x in 0..width {
            let px = region.x() + (x as f32 + 0.5) / scale;
            let tx = ((px - drawn.x()) * per_point).floor();
            if tx < 0. || tx >= tw as f32 {
                continue;
            }
            let from = (ty as usize * tw + tx as usize) * 4;
            let to = (y * width + x) * 4;
            pixels[to..to + 4].copy_from_slice(&source[from..from + 4]);
        }
    }
    Some(dim_and_blur_pixels(
        pixels,
        width,
        height,
        FROST_BLUR * scale,
        1.,
        true,
    ))
}

fn dim_and_blur(
    texture: &gtk::gdk::Texture,
    sigma: f32,
    brightness: f32,
    vertical: bool,
) -> gtk::gdk::Texture {
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let stride = width * 4;
    // `download` writes Cairo's native-endian premultiplied ARGB32.
    let mut pixels = vec![0u8; stride * height];
    texture.download(&mut pixels, stride);
    dim_and_blur_pixels(pixels, width, height, sigma, brightness, vertical)
}

fn dim_and_blur_pixels(
    mut pixels: Vec<u8>,
    mut width: usize,
    mut height: usize,
    mut sigma: f32,
    brightness: f32,
    vertical: bool,
) -> gtk::gdk::Texture {
    // A 2D Gaussian blur with σ >= 4 has negligible energy above half Nyquist;
    // blurring at 0.5× scale cuts CPU blur work and cached texture RAM 4× while
    // GSK linear filtering keeps the soft backdrop visually indistinguishable.
    if vertical && sigma >= 4.0 && width >= 64 && height >= 64 {
        let half_w = width / 2;
        let half_h = height / 2;
        let mut small = vec![0u8; half_w * half_h * 4];
        for y in 0..half_h {
            let row0 = (y * 2) * width * 4;
            let row1 = (y * 2 + 1) * width * 4;
            let dst_row = y * half_w * 4;
            for x in 0..half_w {
                let p00 = row0 + (x * 2) * 4;
                let p10 = p00 + 4;
                let p01 = row1 + (x * 2) * 4;
                let p11 = p01 + 4;
                let dst = dst_row + x * 4;
                for c in 0..4 {
                    let sum = u16::from(pixels[p00 + c])
                        + u16::from(pixels[p10 + c])
                        + u16::from(pixels[p01 + c])
                        + u16::from(pixels[p11 + c]);
                    small[dst + c] = ((sum + 2) >> 2) as u8;
                }
            }
        }
        pixels = small;
        width = half_w;
        height = half_h;
        sigma *= 0.5;
    }
    let stride = width * 4;
    // n box passes of width w have variance n(w² − 1)/12: three per axis,
    // or six along rows alone.
    let passes = if vertical { 3. } else { 6. };
    let box_width = (12.0 * sigma * sigma / passes + 1.0).sqrt();
    let radius = ((box_width - 1.0) / 2.0).round().max(0.0) as usize;
    if radius > 0 {
        let averages = box_averages(radius);
        let mut scratch = vec![0u8; pixels.len()];
        for _ in 0..3 {
            box_pass_with_lut(
                &pixels,
                &mut scratch,
                (width, height),
                radius,
                true,
                &averages,
            );
            box_pass_with_lut(
                &scratch,
                &mut pixels,
                (width, height),
                radius,
                !vertical,
                &averages,
            );
        }
    }
    if (brightness - 1.).abs() > f32::EPSILON {
        let lut: [u8; 256] = std::array::from_fn(|value| (value as f32 * brightness).round() as u8);
        for pixel in pixels.chunks_exact_mut(4) {
            pixel[0] = lut[usize::from(pixel[0])];
            pixel[1] = lut[usize::from(pixel[1])];
            pixel[2] = lut[usize::from(pixel[2])];
        }
    }
    gtk::gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(pixels),
        stride,
    )
    .upcast()
}

fn box_averages(radius: usize) -> Vec<u8> {
    let span = (2 * radius + 1) as u32;
    let half = span / 2;
    (0..=255 * span)
        .map(|sum| ((sum + half) / span) as u8)
        .collect()
}

/// One sliding-window box blur along rows or columns, clamped at the edges.
/// Columns run a row of window sums down the image, so both directions read
/// memory in order, and each sum's rounded average comes from a table built
/// once per radius instead of a division per channel.
#[cfg_attr(not(test), allow(dead_code))]
fn box_pass(src: &[u8], dst: &mut [u8], size: (usize, usize), radius: usize, rows: bool) {
    let averages = box_averages(radius);
    box_pass_with_lut(src, dst, size, radius, rows, &averages);
}

fn box_pass_with_lut(
    src: &[u8],
    dst: &mut [u8],
    (width, height): (usize, usize),
    radius: usize,
    rows: bool,
    averages: &[u8],
) {
    let stride = width * 4;
    if rows {
        let last = width as isize - 1;
        let r = radius as isize;
        for (src, dst) in src.chunks_exact(stride).zip(dst.chunks_exact_mut(stride)) {
            let mut sum = [0u32; 4];
            for i in -r..=r {
                let offset = i.clamp(0, last) as usize * 4;
                for c in 0..4 {
                    sum[c] += u32::from(src[offset + c]);
                }
            }
            for (i, out) in dst.chunks_exact_mut(4).enumerate() {
                let i = i as isize;
                let add = (i + r + 1).clamp(0, last) as usize * 4;
                let sub = (i - r).clamp(0, last) as usize * 4;
                for c in 0..4 {
                    out[c] = averages[sum[c] as usize];
                    sum[c] += u32::from(src[add + c]);
                    sum[c] -= u32::from(src[sub + c]);
                }
            }
        }
        return;
    }
    let last = height - 1;
    let row = |y: usize| &src[y.min(last) * stride..][..stride];
    let mut sums = vec![0u32; stride];
    for y in 0..=radius {
        let count = if y == 0 { radius as u32 + 1 } else { 1 };
        for (sum, &value) in sums.iter_mut().zip(row(y)) {
            *sum += u32::from(value) * count;
        }
    }
    for (y, out) in dst.chunks_exact_mut(stride).enumerate() {
        let (add, sub) = (row(y + radius + 1), row(y.saturating_sub(radius)));
        for (((out, sum), &add), &sub) in out.iter_mut().zip(&mut sums).zip(add).zip(sub) {
            *out = averages[*sum as usize];
            *sum = *sum + u32::from(add) - u32::from(sub);
        }
    }
}

/// A button with a leading shipping icon and a label (`.ui-btn svg` at 15 px).
pub fn icon_button(icon: &str, label: &str, classes: &[&str]) -> (gtk::Button, Icon, gtk::Label) {
    let button = gtk::Button::new();
    for class in classes {
        button.add_css_class(class);
    }
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.set_halign(gtk::Align::Center);
    let glyph = Icon::new(icon, 15).with_stroke(1.7);
    glyph.set_valign(gtk::Align::Center);
    let text = gtk::Label::new(Some(label));
    content.append(&glyph);
    content.append(&text);
    button.set_child(Some(&content));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    (button, glyph, text)
}

/// A button child with a label and a trailing shipping icon (15 px, like
/// `icon_button`'s leading one), for buttons that leave Captures.
pub fn trailing_icon_content(label: &str, icon: &str) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.set_halign(gtk::Align::Center);
    content.append(&gtk::Label::new(Some(label)));
    let glyph = Icon::new(icon, 15).with_stroke(1.7);
    glyph.set_valign(gtk::Align::Center);
    content.append(&glyph);
    content
}

type WidthChanged = Box<dyn Fn(i32)>;

mod watch_imp {
    use super::*;

    #[derive(Default)]
    pub struct WidthWatch {
        pub width: Cell<i32>,
        pub changed: std::cell::RefCell<Option<WidthChanged>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for WidthWatch {
        const NAME: &'static str = "CapturesWidthWatch";
        type Type = super::WidthWatch;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for WidthWatch {
        fn dispose(&self) {
            self.changed.borrow_mut().take();
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for WidthWatch {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            self.obj()
                .first_child()
                .map_or(gtk::SizeRequestMode::ConstantSize, |child| {
                    child.request_mode()
                })
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            self.obj()
                .first_child()
                .map_or((0, 0, -1, -1), |child| child.measure(orientation, for_size))
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if self.width.replace(width) != width
                && let Some(changed) = self.changed.borrow().as_ref()
            {
                changed(width);
            }
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    /// A transparent wrapper that reports its allocated width when it
    /// changes, for layouts that derive a model from width (grid columns).
    pub struct WidthWatch(ObjectSubclass<watch_imp::WidthWatch>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl WidthWatch {
    pub fn new(child: &impl IsA<gtk::Widget>, changed: impl Fn(i32) + 'static) -> Self {
        let widget: Self = glib::Object::new();
        *widget.imp().changed.borrow_mut() = Some(Box::new(changed));
        child.set_parent(&widget);
        widget
    }
}

type Draw = Box<dyn Fn(&gtk::Snapshot, f32, f32)>;

mod area_imp {
    use super::*;

    type Resize = Box<dyn Fn(i32, i32)>;

    #[derive(Default)]
    pub struct SnapshotArea {
        pub draw: std::cell::RefCell<Option<Draw>>,
        pub resize: std::cell::RefCell<Option<Resize>>,
        pub size: std::cell::Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SnapshotArea {
        const NAME: &'static str = "CapturesSnapshotArea";
        type Type = super::SnapshotArea;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("captures-area");
        }
    }

    impl ObjectImpl for SnapshotArea {
        fn dispose(&self) {
            self.draw.borrow_mut().take();
            self.resize.borrow_mut().take();
        }
    }

    impl WidgetImpl for SnapshotArea {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (0, 0, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if width > 0
                && height > 0
                && self.size.replace((width, height)) != (width, height)
                && let Some(resize) = self.resize.borrow().as_ref()
            {
                resize(width, height);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            if let Some(draw) = self.draw.borrow().as_ref() {
                draw(snapshot, widget.width() as f32, widget.height() as f32);
            }
        }
    }
}

glib::wrapper! {
    /// A retained surface that records its render nodes with a callback.
    /// GTK keeps the nodes until `queue_draw`, so pointer motion over other
    /// widgets never re-records it, and textures it appends are uploaded once
    /// and then only transformed.
    pub struct SnapshotArea(ObjectSubclass<area_imp::SnapshotArea>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SnapshotArea {
    pub fn new(draw: impl Fn(&gtk::Snapshot, f32, f32) + 'static) -> Self {
        let widget: Self = glib::Object::new();
        *widget.imp().draw.borrow_mut() = Some(Box::new(draw));
        widget
    }

    pub fn set_draw(&self, draw: impl Fn(&gtk::Snapshot, f32, f32) + 'static) {
        *self.imp().draw.borrow_mut() = Some(Box::new(draw));
        self.queue_draw();
    }

    pub fn set_resize(&self, resize: impl Fn(i32, i32) + 'static) {
        let size = (self.width(), self.height());
        if size.0 > 0 && size.1 > 0 {
            resize(size.0, size.1);
            self.imp().size.set(size);
        }
        *self.imp().resize.borrow_mut() = Some(Box::new(resize));
    }
}

#[cfg(test)]
mod tests {
    use super::box_pass;

    #[test]
    fn box_pass_rounds_the_edge_clamped_window_average_along_rows_and_columns() {
        let (width, height) = (7, 5);
        let pixels: Vec<u8> = (0..width * height * 4)
            .map(|i| (i * 37 % 251) as u8)
            .collect();
        // Radius 6 reaches past both edges on both axes.
        for radius in [1, 2, 6] {
            let span = 2 * radius + 1;
            for rows in [true, false] {
                let mut out = vec![0; pixels.len()];
                box_pass(&pixels, &mut out, (width, height), radius, rows);
                for y in 0..height {
                    for x in 0..width {
                        for c in 0..4 {
                            let sum: usize = (0..span)
                                .map(|k| {
                                    let (sx, sy) = if rows {
                                        ((x + k).saturating_sub(radius).min(width - 1), y)
                                    } else {
                                        (x, (y + k).saturating_sub(radius).min(height - 1))
                                    };
                                    usize::from(pixels[(sy * width + sx) * 4 + c])
                                })
                                .sum();
                            assert_eq!(
                                usize::from(out[(y * width + x) * 4 + c]),
                                (sum + span / 2) / span,
                                "radius {radius} rows {rows} at {x},{y} channel {c}"
                            );
                        }
                    }
                }
            }
        }
    }
}
