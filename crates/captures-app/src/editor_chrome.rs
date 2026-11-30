//! Shipping screenshot-editor chrome shared by both native hosts: the header,
//! tool rail and Layers panel copy, tooltips, icon names and responsive rules
//! from `ScreenshotEditor.tsx` and `styles/editor-image.css`.
//!
//! Hosts own drawing and input. Nothing here edits a document, draft or output.

use crate::editor::{Element, Rect};

/// Header row height (`.screenshot-editor-header-main { min-height: 52px }`).
pub const HEADER_HEIGHT: f64 = 52.;
/// Left tool rail column width (`grid-template-columns: 56px …`).
pub const RAIL_WIDTH: f64 = 56.;
/// Rail button side (`.screenshot-tool-rail button { width: 38px }`).
pub const RAIL_BUTTON: f64 = 38.;
/// Header icon buttons and grouped controls (`min-height: 34px`).
pub const HEADER_CONTROL: f64 = 34.;
/// Zoom group buttons (`.screenshot-editor-zoom > button { width: 30px }`).
pub const ZOOM_BUTTON: f64 = 30.;
/// Canvas width/height fields (`.screenshot-canvas-dim .number-input`).
pub const CANVAS_FIELD: f64 = 74.;
/// Shapes flyout grid (`grid-template-columns: repeat(3, 44px)`).
pub const SHAPE_FLYOUT_COLUMNS: usize = 3;
pub const SHAPE_FLYOUT_BUTTON: f64 = 44.;
/// Below this window width shipping hides undo/redo and narrows zoom controls.
pub const COMPACT_WIDTH: f64 = 1040.;

/// Width-dependent header rules from the `max-width: 1040px` media query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeaderLayout {
    /// Undo/Redo buttons stay available through Cmd/Ctrl Z when hidden.
    pub show_history: bool,
    pub zoom_slider_width: f64,
    pub zoom_preset_width: f64,
}

#[must_use]
pub fn header_layout(window_width: f64) -> HeaderLayout {
    // `max-width: 1040px` includes 1040 itself.
    let compact = window_width <= COMPACT_WIDTH;
    HeaderLayout {
        show_history: !compact,
        zoom_slider_width: if compact { 72. } else { 92. },
        zoom_preset_width: if compact { 72. } else { 76. },
    }
}

/// Header copy. Tooltips are the shipping `title` attributes; labels are the
/// accessible names.
pub mod header {
    pub const CANVAS: &str = "Canvas";
    pub const CANVAS_WIDTH: &str = "Canvas width";
    pub const CANVAS_HEIGHT: &str = "Canvas height";
    pub const TRIM: &str = "Trim edges";
    pub const TRIM_TOOLTIP: &str = "Shrink the canvas to the edges of visible layers";
    pub const UNDO: &str = "Undo";
    pub const REDO: &str = "Redo";
    pub const ZOOM_GROUP: &str = "Canvas zoom controls";
    pub const FIT: &str = "Fit canvas";
    pub const FIT_TOOLTIP: &str = "Fit canvas to window";
    pub const ZOOM_OUT: &str = "Zoom out";
    pub const ZOOM_IN: &str = "Zoom in";
    pub const ZOOM_SLIDER: &str = "Canvas zoom";
    pub const ZOOM_SLIDER_TOOLTIP: &str = "Drag to zoom · Pinch or Command/Ctrl + scroll also work";
    pub const ZOOM_PRESET: &str = "Canvas zoom preset";
    pub const ZOOM_PRESET_TOOLTIP: &str = "Zoom presets";
    pub const ZOOM_PRESETS: [f64; 3] = [50., 100., 200.];
    pub const ADD_IMAGES: &str = "Add images";
    pub const RECENTER: &str = "Recenter";
    /// Dismissing the restored-draft notice preserves the autosaved edits.
    pub const DRAFT_RESTORED: &str = "Restored unsaved edits from last time.";
    pub const DRAFT_DISMISS: &str = "Dismiss";
    pub const DRAFT_DISMISS_LABEL: &str = "Dismiss restored-edits notice";
}

/// Shipping zoom value label: integers as-is, otherwise one decimal with
/// `toFixed`'s ties-away rounding (12.25 → `12.3%`).
#[must_use]
pub fn zoom_label(percent: f64) -> String {
    if percent.fract() == 0. {
        format!("{percent:.0}%")
    } else {
        format!("{:.1}%", (percent * 10.).round() / 10.)
    }
}

/// Shipping `isCanvasMostlyOffscreen`: Recenter fades in when free pan leaves
/// no overlap or only a sliver (under 48×48 points or 4% of the canvas).
#[must_use]
pub fn canvas_mostly_offscreen(viewport: Rect, canvas: Rect) -> bool {
    let overlap = |a0: f64, a1: f64, b0: f64, b1: f64| (a1.min(b1) - a0.max(b0)).max(0.);
    let area = overlap(
        canvas.x,
        canvas.x + canvas.width,
        viewport.x,
        viewport.x + viewport.width,
    ) * overlap(
        canvas.y,
        canvas.y + canvas.height,
        viewport.y,
        viewport.y + viewport.height,
    );
    if area <= 0. {
        return true;
    }
    area < (48_f64 * 48.).min((canvas.width * canvas.height).max(1.) * 0.04)
}

/// One left-rail tool, in shipping order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailTool {
    /// Host tool key; also the keyboard shortcut in lower case where present.
    pub key: &'static str,
    /// Shared icon name for [`crate::icons::paths`].
    pub icon: &'static str,
    pub label: &'static str,
    pub shortcut: Option<&'static str>,
}

impl RailTool {
    /// Accessible name and `title`, e.g. `Select & move (V)`.
    #[must_use]
    pub fn name(&self) -> String {
        item_name(self.label, self.shortcut)
    }
}

pub const SHAPES_KEY: &str = "shapes";
pub const SHAPES_LABEL: &str = "Shapes";

/// Shipping `RAIL_TOOL_ITEMS` with the grouped Shapes button before Arrow.
/// The glass hover tip shows only `label`; `name()` is the accessible name.
pub const RAIL_TOOLS: [RailTool; 7] = [
    RailTool {
        key: "v",
        icon: "select",
        label: "Select & move",
        shortcut: Some("V"),
    },
    RailTool {
        key: "c",
        icon: "crop",
        label: "Crop",
        shortcut: Some("C"),
    },
    RailTool {
        key: "t",
        icon: "text",
        label: "Text",
        shortcut: Some("T"),
    },
    RailTool {
        key: SHAPES_KEY,
        icon: "shapes",
        label: SHAPES_LABEL,
        shortcut: None,
    },
    RailTool {
        key: "a",
        icon: "arrow",
        label: "Arrow",
        shortcut: Some("A"),
    },
    RailTool {
        key: "p",
        icon: "pen",
        label: "Freehand",
        shortcut: Some("P"),
    },
    RailTool {
        key: "b",
        icon: "remove-bg",
        label: "Eraser",
        shortcut: Some("B"),
    },
];

/// Shipping `SHAPE_GROUP_ITEMS`; `key` doubles as the icon name.
pub const SHAPE_TOOLS: [RailTool; 6] = [
    RailTool {
        key: "rectangle",
        icon: "rectangle",
        label: "Rectangle",
        shortcut: Some("R"),
    },
    RailTool {
        key: "ellipse",
        icon: "ellipse",
        label: "Ellipse",
        shortcut: Some("O"),
    },
    RailTool {
        key: "line",
        icon: "line",
        label: "Line",
        shortcut: Some("L"),
    },
    RailTool {
        key: "triangle",
        icon: "triangle",
        label: "Triangle",
        shortcut: None,
    },
    RailTool {
        key: "diamond",
        icon: "diamond",
        label: "Diamond",
        shortcut: Some("D"),
    },
    RailTool {
        key: "star",
        icon: "star",
        label: "Star",
        shortcut: Some("S"),
    },
];

fn item_name(label: &str, shortcut: Option<&str>) -> String {
    shortcut.map_or_else(|| label.to_owned(), |key| format!("{label} ({key})"))
}

/// The Shapes button `title`: `Shapes · Rectangle (R)` for the active or last
/// grouped shape. Unknown keys fall back to the first shape, like shipping.
#[must_use]
pub fn shapes_tooltip(current: &str) -> String {
    let item = SHAPE_TOOLS
        .iter()
        .find(|item| item.key == current)
        .unwrap_or(&SHAPE_TOOLS[0]);
    format!("{SHAPES_LABEL} · {}", item.name())
}

/// Properties heading for a tool (`toolLabel`): the rail/flyout label, or
/// shipping's `Properties` fallback. Background tools share `Eraser`.
#[must_use]
pub fn tool_label(key: &str) -> &'static str {
    match key {
        "wand" | "erase" | "restore" => "Eraser",
        "pen" | "freehand" => "Freehand",
        _ => RAIL_TOOLS
            .iter()
            .chain(SHAPE_TOOLS.iter())
            .find(|item| item.key == key && item.key != SHAPES_KEY)
            .map_or("Properties", |item| item.label),
    }
}

/// Layers panel copy.
pub mod layers {
    pub const TITLE: &str = "Layers";
    pub const ADD: &str = "Add image layer";
    pub const HIDE: &str = "Hide layer";
    pub const SHOW: &str = "Show layer";
    pub const LOCK: &str = "Lock layer";
    pub const UNLOCK: &str = "Unlock layer";
    pub const MENU: &str = "Layer settings and actions";
    pub const DRAG: &str = "Drag to reorder";
    pub const LOCKED: &str = "Layer is locked";
    pub const RENAME: &str = "Double-click to rename";
}

/// Shipping `elementLabel`: the Properties heading for a selected layer.
#[must_use]
pub fn element_label(element: &Element) -> String {
    match element {
        Element::Image(image) => image.name.clone(),
        Element::Text(_) => "Text".into(),
        Element::Path(_) => "Freehand drawing".into(),
        Element::Shape(shape) => {
            let mut chars = shape.shape.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

/// Shipping `elementLayerName`: text layers show their first line (up to 42
/// characters, after trimming), otherwise [`element_label`].
#[must_use]
pub fn layer_name(element: &Element) -> String {
    if let Element::Text(text) = element {
        let first = text.text.trim().split('\n').next().unwrap_or_default();
        let name: String = first.chars().take(42).collect();
        return if name.is_empty() { "Text".into() } else { name };
    }
    element_label(element)
}

/// Shipping `elementKindLabel`, the muted second line of a layer row.
#[must_use]
pub fn layer_kind(element: &Element) -> &'static str {
    match element {
        Element::Image(image) if image.source == "background" => {
            if image.base.locked {
                "Locked background"
            } else {
                "Background"
            }
        }
        Element::Image(_) => "Image",
        Element::Text(_) => "Text",
        Element::Path(_) => "Drawing",
        Element::Shape(_) => "Shape",
    }
}

/// Row accessible names: `Hide Name` / `Show Name`, `Lock Name` / `Unlock Name`.
#[must_use]
pub fn visibility_label(element: &Element) -> String {
    let verb = if element.base().visible {
        "Hide"
    } else {
        "Show"
    };
    format!("{verb} {}", layer_name(element))
}

#[must_use]
pub fn lock_label(element: &Element) -> String {
    let verb = if element.base().locked {
        "Unlock"
    } else {
        "Lock"
    };
    format!("{verb} {}", layer_name(element))
}

#[must_use]
pub fn menu_label(element: &Element) -> String {
    format!("Layer settings for {}", layer_name(element))
}

/// Icon shown in a layer row's preview well when the host has no thumbnail.
#[must_use]
pub fn layer_icon(element: &Element) -> &'static str {
    match element {
        Element::Image(_) => "image",
        Element::Text(_) => "text",
        Element::Path(_) => "pen",
        Element::Shape(shape) => match shape.shape.as_str() {
            "ellipse" => "ellipse",
            "line" => "line",
            "arrow" => "arrow",
            "triangle" => "triangle",
            "diamond" => "diamond",
            "star" => "star",
            _ => "rectangle",
        },
    }
}

/// Shipping `ColorField` swatches and the `CanvasBackgroundPicker` card from
/// `ScreenshotEditor.tsx` and `styles/editor-image.css`. Hosts draw the row;
/// the palette, copy, selection rule and grid math are shared here.
pub mod colors {
    /// `COLOR_SWATCHES`, in row order. A custom-color tile follows them.
    pub const SWATCHES: [&str; 8] = [
        "#ff3b5c", "#ff8a22", "#ffd22e", "#36c96b", "#2d9cff", "#8b5cf6", "#111318", "#ffffff",
    ];
    /// Swatches plus the trailing custom-color tile.
    pub const TILE_COUNT: usize = SWATCHES.len() + 1;
    /// `DEFAULT_CANVAS_BACKGROUND`: restored when Solid is first turned on.
    pub const DEFAULT_CANVAS_BACKGROUND: &str = "#f7f7f5";
    /// Swatch circle and custom tile side (`width: 24px`).
    pub const TILE: f64 = 24.;
    /// Custom tile inner inset (`::after { inset: 4px }`).
    pub const CUSTOM_INSET: f64 = 4.;
    /// Panel rows: `repeat(auto-fill, minmax(44px, 1fr))`.
    pub const CELL: f64 = 44.;
    /// Canvas background card: `minmax(36px, 1fr)`.
    pub const COMPACT_CELL: f64 = 36.;
    /// Canvas background card `min-width`.
    pub const MENU_WIDTH: f64 = 248.;

    pub const BACKGROUND: &str = "Background color";
    pub const BACKGROUND_TOOLTIP: &str = "Canvas background color";
    /// Card and color-field accessible name.
    pub const CANVAS_BACKGROUND: &str = "Canvas background";
    pub const SOLID_BACKGROUND: &str = "Solid background";
    pub const CUSTOM_COLOR: &str = "Custom color";
    pub const STROKE_COLOR: &str = "Stroke color";
    pub const FILL_COLOR: &str = "Fill color";
    pub const SHADOW_COLOR: &str = "Shadow color";
    /// Text layer glyph colour (`ColorField label="Text color"`).
    pub const TEXT_COLOR: &str = "Text color";
    /// New text and open-stroke drawing defaults (`label="Color"`).
    pub const COLOR: &str = "Color";

    /// A swatch's accessible name, e.g. "Stroke color: #ff3b5c".
    #[must_use]
    pub fn swatch_label(field: &str, color: &str) -> String {
        format!("{field}: {color}")
    }

    /// The background trigger's accessible name.
    #[must_use]
    pub fn background_label(background: Option<&str>) -> String {
        format!("{BACKGROUND}: {}", background.unwrap_or("transparent"))
    }

    /// Shipping marks a swatch active when the value starts with it, ignoring
    /// case, so `#FF3B5C80` still selects `#ff3b5c`.
    #[must_use]
    pub fn swatch_active(value: &str, swatch: &str) -> bool {
        value
            .get(..swatch.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(swatch))
    }

    /// The custom picker's `#rrggbb` seed (`value.slice(0, 7)`), lowercased.
    #[must_use]
    pub fn custom_seed(value: &str) -> String {
        value.get(..7).unwrap_or(value).to_ascii_lowercase()
    }

    /// One laid-out swatch grid.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Grid {
        pub columns: usize,
        pub rows: usize,
        /// Each `1fr` column; tiles centre in their cell.
        pub cell_width: f64,
    }

    impl Grid {
        /// Centre of tile `index` relative to the grid's top-left, given the
        /// CSS row gap and vertical padding.
        #[must_use]
        pub fn center(&self, index: usize, row_gap: f64, padding: f64) -> (f64, f64) {
            let column = index % self.columns;
            let row = index / self.columns;
            (
                (column as f64 + 0.5) * self.cell_width,
                padding + row as f64 * (TILE + row_gap) + TILE / 2.,
            )
        }

        /// Total height including vertical padding.
        #[must_use]
        pub fn height(&self, row_gap: f64, padding: f64) -> f64 {
            2. * padding + self.rows as f64 * TILE + self.rows.saturating_sub(1) as f64 * row_gap
        }
    }

    /// `repeat(auto-fill, minmax(min_cell, 1fr))` for all tiles at `width`.
    #[must_use]
    pub fn grid(width: f64, min_cell: f64) -> Grid {
        let width = if width.is_finite() { width.max(0.) } else { 0. };
        let fit = if min_cell > 0. {
            (width / min_cell).floor()
        } else {
            1.
        };
        let columns = (fit as usize).clamp(1, TILE_COUNT);
        // auto-fill keeps empty tracks when every tile fits on one row.
        let tracks = (fit as usize).max(1);
        Grid {
            columns,
            rows: TILE_COUNT.div_ceil(columns),
            cell_width: if width > 0. {
                width / tracks as f64
            } else {
                min_cell
            },
        }
    }

    /// The custom-color popover every host opens from the custom tile and the
    /// Preferences color wells: a hue/saturation wheel, a brightness slider
    /// and, for colors that keep alpha, an opacity slider. Values are
    /// `#rrggbb`, or `#rrggbbaa` when translucent, which the renderer reads.
    pub mod picker {
        pub const HUE: &str = "Hue";
        pub const SATURATION: &str = "Saturation";
        pub const BRIGHTNESS: &str = "Brightness";
        pub const OPACITY: &str = "Opacity";
        /// Card padding (`--s-3`) and the gap between its rows.
        pub const PADDING: f64 = 12.;
        pub const GAP: f64 = 12.;
        /// Wheel diameter; the card is this plus padding wide.
        pub const WHEEL: f64 = 184.;
        /// Slider row height (the thumb) and its track height.
        pub const SLIDER: f64 = 16.;
        pub const TRACK: f64 = 10.;
        /// The wheel's selection ring diameter.
        pub const MARKER: f64 = 12.;
        /// Keyboard step for every channel, as a fraction of its range.
        pub const STEP: f64 = 0.01;

        #[must_use]
        pub fn width() -> f64 {
            WHEEL + 2. * PADDING
        }

        #[must_use]
        pub fn height(alpha: bool) -> f64 {
            let sliders = if alpha { 2. } else { 1. };
            2. * PADDING + WHEEL + sliders * (GAP + SLIDER)
        }

        /// Top edge of slider `index` (0 brightness, 1 opacity) in the card.
        #[must_use]
        pub fn slider_top(index: usize) -> f64 {
            PADDING + WHEEL + GAP + index as f64 * (SLIDER + GAP)
        }

        /// Hue, saturation and brightness in `0..=1` (hue in turns) plus alpha.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Hsva {
            pub h: f64,
            pub s: f64,
            pub v: f64,
            pub a: f64,
        }

        impl Hsva {
            /// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, as the renderer reads.
            #[must_use]
            pub fn parse(value: &str) -> Option<Self> {
                let hex = value.trim().strip_prefix('#')?;
                if !hex.is_ascii() {
                    return None;
                }
                let expanded: String = match hex.len() {
                    3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
                    6 | 8 => hex.to_owned(),
                    _ => return None,
                };
                let channel = |i: usize| {
                    u8::from_str_radix(&expanded[i..i + 2], 16).map(|v| f64::from(v) / 255.)
                };
                let (r, g, b) = (channel(0).ok()?, channel(2).ok()?, channel(4).ok()?);
                let a = if expanded.len() == 8 {
                    channel(6).ok()?
                } else {
                    1.
                };
                Some(Self::from_rgb(r, g, b, a))
            }

            #[must_use]
            pub fn from_rgb(r: f64, g: f64, b: f64, a: f64) -> Self {
                let max = r.max(g).max(b);
                let delta = max - r.min(g).min(b);
                let h = if delta == 0. {
                    0.
                } else if max == r {
                    ((g - b) / delta).rem_euclid(6.) / 6.
                } else if max == g {
                    ((b - r) / delta + 2.) / 6.
                } else {
                    ((r - g) / delta + 4.) / 6.
                };
                let s = if max == 0. { 0. } else { delta / max };
                Self { h, s, v: max, a }
            }

            /// sRGB channels in `0..=1`.
            #[must_use]
            pub fn rgb(&self) -> (f64, f64, f64) {
                let h = self.h.rem_euclid(1.) * 6.;
                let c = self.v * self.s;
                let x = c * (1. - (h % 2. - 1.).abs());
                let (r, g, b) = match h as u8 {
                    0 => (c, x, 0.),
                    1 => (x, c, 0.),
                    2 => (0., c, x),
                    3 => (0., x, c),
                    4 => (x, 0., c),
                    _ => (c, 0., x),
                };
                let m = self.v - c;
                (r + m, g + m, b + m)
            }

            /// Lowercase `#rrggbb`, with an alpha byte only when `alpha` is
            /// allowed and the color is translucent.
            #[must_use]
            pub fn hex(&self, alpha: bool) -> String {
                let byte = |v: f64| (v.clamp(0., 1.) * 255.).round() as u8;
                let (r, g, b) = self.rgb();
                let mut hex = format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b));
                if alpha && byte(self.a) < 255 {
                    hex.push_str(&format!("{:02x}", byte(self.a)));
                }
                hex
            }

            /// Pick hue and saturation from a point `(dx, dy)` relative to the
            /// wheel's center, y down: red at 3 o'clock, hue turning
            /// counterclockwise, white at the center (the macOS color wheel).
            pub fn pick_wheel(&mut self, dx: f64, dy: f64, radius: f64) {
                if radius <= 0. {
                    return;
                }
                let distance = dx.hypot(dy);
                if distance > 0. {
                    self.h = ((-dy).atan2(dx) / std::f64::consts::TAU).rem_euclid(1.);
                }
                self.s = (distance / radius).min(1.);
            }

            /// The selection's offset from the wheel's center, y down.
            #[must_use]
            pub fn wheel_offset(&self, radius: f64) -> (f64, f64) {
                let angle = self.h * std::f64::consts::TAU;
                (
                    angle.cos() * self.s * radius,
                    -angle.sin() * self.s * radius,
                )
            }

            /// A slider position in `0..=1` from `x` across a track.
            #[must_use]
            pub fn track_value(x: f64, left: f64, width: f64) -> f64 {
                if width <= 0. {
                    0.
                } else {
                    ((x - left) / width).clamp(0., 1.)
                }
            }
        }
    }
}

/// Shipping Eraser properties (`ScreenshotEditor.tsx`, the `remove-bg`
/// section): Wand Tolerance, brush Size and Softness `RangeSlider`s with their
/// marks, and the hint under each mode.
pub mod eraser {
    pub const INTRO: &str = "Remove a color, paint it out, or paint it back.";
    pub const TOLERANCE: &str = "Tolerance";
    pub const TOLERANCE_LABEL: &str = "Color tolerance";
    /// Slider values are the wand's own 0–255 channel-distance tolerance,
    /// unscaled; shipping simply stops the slider at 120.
    pub const TOLERANCE_RANGE: (f64, f64) = (0., 120.);
    pub const TOLERANCE_MARKS: [(f64, &str); 4] =
        [(0., "0"), (36., "36"), (80., "80"), (120., "120")];
    pub const CONTIGUOUS: &str = "Contiguous only";
    pub const WAND_CONTIGUOUS_HINT: &str = "Click a color to remove that area.";
    pub const WAND_EVERYWHERE_HINT: &str = "Click a color to remove it everywhere in the layer.";
    pub const SIZE: &str = "Size";
    pub const SIZE_LABEL: &str = "Brush size";
    pub const SIZE_RANGE: (f64, f64) = (4., 120.);
    pub const SIZE_MARKS: [(f64, &str); 4] = [(4., "4"), (28., "28"), (64., "64"), (120., "120")];
    pub const SOFTNESS: &str = "Softness";
    pub const SOFTNESS_LABEL: &str = "Brush softness";
    pub const SOFTNESS_RANGE: (f64, f64) = (0., 100.);
    pub const SOFTNESS_MARKS: [(f64, &str); 3] = [(0., "Hard"), (50., "50%"), (100., "Soft")];
    pub const ERASE_HINT: &str = "Paint to erase.";
    pub const RESTORE_HINT: &str = "Paint to put back what you erased.";

    #[must_use]
    pub fn wand_hint(contiguous: bool) -> &'static str {
        if contiguous {
            WAND_CONTIGUOUS_HINT
        } else {
            WAND_EVERYWHERE_HINT
        }
    }

    /// Readouts: `${tolerance}`, `${size} px`, `${softness}%`.
    #[must_use]
    pub fn tolerance_text(value: f64) -> String {
        format!("{}", value.round())
    }

    #[must_use]
    pub fn size_text(value: f64) -> String {
        format!("{} px", value.round())
    }

    #[must_use]
    pub fn softness_text(value: f64) -> String {
        format!("{}%", value.round())
    }
}

/// Shipping `.screenshot-brush-cursor`: the Erase/Restore ring that replaces
/// the system cursor over an image, since system cursors cannot grow past
/// about 128 px. The ring is not clipped to the image or canvas.
pub mod brush_cursor {
    /// `border: 1.5px solid rgba(255, 255, 255, 0.92)`.
    pub const RING_WIDTH: f64 = 1.5;
    pub const RING_RGBA: [f64; 4] = [1., 1., 1., 0.92];
    /// Erase: `background: rgba(255, 255, 255, 0.04)`.
    pub const ERASE_FILL_RGBA: [f64; 4] = [1., 1., 1., 0.04];
    /// Restore: a dashed ring over `rgba(var(--theme-accent-rgb), 0.08)`.
    pub const RESTORE_FILL_ACCENT_ALPHA: f64 = 0.08;
    /// CSS `dashed` for a 1.5 px border: three-width dashes, two-width gaps.
    pub const RESTORE_DASH: [f64; 2] = [4.5, 3.];
    /// `box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.55)` just outside the border.
    pub const HALO_WIDTH: f64 = 1.;
    pub const HALO_RGBA: [f64; 4] = [0., 0., 0., 0.55];
    /// `inset 0 0 0 1px rgba(0, 0, 0, 0.28)` just inside the border.
    pub const INSET_WIDTH: f64 = 1.;
    pub const INSET_RGBA: [f64; 4] = [0., 0., 0., 0.28];

    /// Shipping `removeBgBrushScreenDiameter`: the document brush size at the
    /// current display scale, never below one view point.
    #[must_use]
    pub fn screen_diameter(size: f64, display_scale: f64) -> f64 {
        let diameter = size * display_scale.max(0.01);
        if diameter.is_finite() {
            diameter.max(1.)
        } else {
            1.
        }
    }

    /// What the canvas shows under the pointer while Erase or Restore is the tool.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Hover {
        /// Hide the system cursor and draw the ring at the pointer.
        Ring,
        /// Shipping `not-allowed`: the pointer is off every visible image.
        NotAllowed,
        /// Pan-ready or panning: the host's pan cursor, no ring.
        Pan,
    }

    /// Shipping `syncRemoveBgHoverCursor`: the ring follows the pointer over a
    /// visible image and for the whole stroke once one starts, even off the
    /// image; panning hides it.
    #[must_use]
    pub fn hover(over_image: bool, stroking: bool, panning: bool) -> Hover {
        if panning {
            Hover::Pan
        } else if stroking || over_image {
            Hover::Ring
        } else {
            Hover::NotAllowed
        }
    }
}

/// Shipping text format buttons (`.screenshot-format-buttons`): B, I, then
/// the three alignment icons, in one five-column row.
pub mod text_format {
    /// The inline canvas editor's accessible name (shipping `aria-label`).
    pub const INLINE_LABEL: &str = "Edit text on canvas";
    pub const BOLD: &str = "Bold";
    pub const ITALIC: &str = "Italic";
    /// `(value, accessible name, icon)`.
    pub const ALIGN: [(&str, &str, &str); 3] = [
        ("left", "Align left", "align-left"),
        ("center", "Align center", "align-center"),
        ("right", "Align right", "align-right"),
    ];
    /// Five equal columns separated by `--s-2`; buttons are 32 px tall.
    pub const COLUMNS: usize = 5;
    pub const BUTTON_HEIGHT: f64 = 32.;
    /// Glyph and icon size (`svg { width: 14px }`, 1.8 stroke).
    pub const ICON: f64 = 14.;
}

/// The quick format bar that floats over a selected text layer under Select:
/// Font, Smaller / size / Larger, then the [`text_format`] buttons. It edits
/// the same fields as the inspector, so the properties panel stays in sync.
/// The quick bar over a selected image, shape or drawing under Select, the
/// counterpart of [`text_quick_bar`]: Rotate left / right, Flip horizontal /
/// vertical (images only), then Opacity. Placement is
/// [`text_quick_bar::place`]; controls are [`text_quick_bar::CONTROL`] high.
pub mod layer_quick_bar {
    pub const LABEL: &str = "Layer quick actions";
    pub const ROTATE_LEFT: &str = "Rotate left";
    pub const ROTATE_RIGHT: &str = "Rotate right";
    pub const FLIP_HORIZONTAL: &str = "Flip horizontal";
    pub const FLIP_VERTICAL: &str = "Flip vertical";
    pub const OPACITY: &str = "Opacity";
    /// The opacity slider's and its readout's widths.
    pub const OPACITY_WIDTH: f64 = 96.;
    pub const READOUT_WIDTH: f64 = 40.;

    /// A shape's or drawing's rotation after a quarter turn (images rotate
    /// their pixels with `ImageTransform` instead), kept in (-π, π] and
    /// snapped to exactly 0 so repeated turns stay tidy.
    #[must_use]
    pub fn quarter_turn(radians: f64, clockwise: bool) -> f64 {
        let turned = radians
            + if clockwise {
                std::f64::consts::FRAC_PI_2
            } else {
                -std::f64::consts::FRAC_PI_2
            };
        let wrapped = turned.sin().atan2(turned.cos());
        if wrapped.abs() < 1e-9 { 0. } else { wrapped }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::f64::consts::{FRAC_PI_2, PI};

        #[test]
        fn quarter_turns_wrap_and_return_to_zero() {
            assert!((quarter_turn(0., true) - FRAC_PI_2).abs() < 1e-12);
            assert!((quarter_turn(0., false) + FRAC_PI_2).abs() < 1e-12);
            // Four clockwise turns come back to exactly 0.
            let mut angle = 0.;
            for _ in 0..4 {
                angle = quarter_turn(angle, true);
            }
            assert_eq!(angle, 0.);
            // Past π wraps to the negative side.
            assert!((quarter_turn(PI, true) + FRAC_PI_2).abs() < 1e-12);
            // A free angle turns by exactly a quarter.
            assert!((quarter_turn(0.3, true) - (0.3 + FRAC_PI_2)).abs() < 1e-12);
        }
    }
}

pub mod text_quick_bar {
    pub const LABEL: &str = "Text options";
    pub const FONT: &str = "Font";
    pub const SMALLER: &str = "Smaller text";
    pub const LARGER: &str = "Larger text";
    pub const SIZE: &str = "Text size";
    /// Smaller / Larger walk this ladder (within the 8–512 text size range).
    pub const SIZES: [f64; 24] = [
        8., 10., 12., 14., 16., 18., 20., 24., 28., 32., 36., 40., 48., 56., 64., 72., 96., 128.,
        160., 200., 256., 320., 400., 512.,
    ];
    /// Control height; the bar adds [`PADDING`] around one row of controls.
    pub const CONTROL: f64 = 28.;
    pub const PADDING: f64 = 4.;
    /// Gap between controls and around the separators.
    pub const GAP: f64 = 4.;
    pub const FONT_WIDTH: f64 = 116.;
    pub const SIZE_WIDTH: f64 = 36.;
    /// Space between the bar and the layer's selection box.
    pub const OFFSET: f64 = 10.;

    /// The next ladder size above or below `current`; `current` itself when
    /// it is already at that end.
    #[must_use]
    pub fn step(current: f64, larger: bool) -> f64 {
        let next = if larger {
            SIZES.iter().copied().find(|size| *size > current + 1e-9)
        } else {
            SIZES
                .iter()
                .rev()
                .copied()
                .find(|size| *size < current - 1e-9)
        };
        next.unwrap_or(current)
    }

    /// Where the bar goes, in viewport coordinates (y down): centred above
    /// the selection box `(x, y, width, height)`, below it when there is no
    /// room above, and kept inside the viewport.
    #[must_use]
    pub fn place(selection: [f64; 4], bar: [f64; 2], viewport: [f64; 2]) -> [f64; 2] {
        let [x, y, width, height] = selection;
        let [bar_width, bar_height] = bar;
        let [view_width, view_height] = viewport;
        let left = (x + width / 2. - bar_width / 2.).min(view_width - bar_width - OFFSET);
        let above = y - OFFSET - bar_height;
        let top = if above >= OFFSET {
            above
        } else {
            (y + height + OFFSET).min(view_height - bar_height - OFFSET)
        };
        [left.max(OFFSET), top.max(OFFSET)]
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn steps_walk_the_ladder_from_any_size() {
            assert_eq!(step(32., true), 36.);
            assert_eq!(step(32., false), 28.);
            // An authored size between rungs goes to the neighbouring rung.
            assert_eq!(step(33., true), 36.);
            assert_eq!(step(33., false), 32.);
            assert_eq!(step(512., true), 512.);
            assert_eq!(step(8., false), 8.);
            assert_eq!(step(5., true), 8.);
        }

        #[test]
        fn place_prefers_above_then_below_and_stays_inside() {
            // Room above: centred over the selection.
            assert_eq!(
                place([200., 200., 100., 40.], [180., 36.], [800., 600.]),
                [160., 154.]
            );
            // Top of the viewport: below the selection instead.
            assert_eq!(
                place([200., 20., 100., 40.], [180., 36.], [800., 600.]),
                [160., 70.]
            );
            // Right edge: pulled left to stay inside.
            assert_eq!(
                place([760., 200., 100., 40.], [180., 36.], [800., 600.]),
                [610., 154.]
            );
        }
    }
}

/// Shipping `DrawToolPreview`: the stroke or brush sample above the drawing
/// defaults in Properties. Geometry is in the shipping SVG's `0 0 160 72`
/// view box; hosts fit that box (`preserveAspectRatio` meet) into an
/// [`HEIGHT`]-tall checkerboard card and apply the colour, fill and opacity.
pub mod draw_preview {
    use crate::editor::{ClosedShapeKind, Point, Rect};
    use serde::Serialize;

    pub const VIEWBOX: [f64; 2] = [160., 72.];
    /// `.screenshot-draw-preview { height: 88px }`, border included.
    pub const HEIGHT: f64 = 88.;
    /// Checkerboard square: `background-size: 16px` gives 8 px squares.
    pub const CHECKER: f64 = 8.;
    pub const STROKE_LABEL: &str = "Stroke preview";
    pub const BRUSH_LABEL: &str = "Brush preview";

    #[derive(Clone, Debug, PartialEq, Serialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum Shape {
        RoundedRect {
            rect: Rect,
            radius: f64,
        },
        Ellipse {
            rect: Rect,
        },
        /// A polyline; `closed` paths take the fill colour.
        Path {
            points: Vec<Point>,
            closed: bool,
        },
    }

    /// The Erase/Restore brush dab: opaque to `hard_stop` (0...1 of the
    /// radius), then fading to clear at the rim, in `--solid`.
    #[derive(Clone, Copy, Debug, PartialEq, Serialize)]
    pub struct Brush {
        pub center: Point,
        pub radius: f64,
        pub hard_stop: f64,
    }

    #[derive(Clone, Debug, PartialEq, Serialize)]
    pub struct Preview {
        /// The card's accessible name.
        pub label: &'static str,
        /// View-box stroke width; 0 draws no stroke.
        pub stroke_width: f64,
        pub shapes: Vec<Shape>,
        pub brush: Option<Brush>,
    }

    fn point(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Flatten the shipping pen sample
    /// `M22 48c18-28 28-32 38-12s18 16 36-16 22-8 42 8` into a polyline.
    fn pen_path() -> Vec<Point> {
        let segments = [
            [
                point(22., 48.),
                point(40., 20.),
                point(50., 16.),
                point(60., 36.),
            ],
            [
                point(60., 36.),
                point(70., 56.),
                point(78., 52.),
                point(96., 20.),
            ],
            [
                point(96., 20.),
                point(114., -12.),
                point(118., 12.),
                point(138., 28.),
            ],
        ];
        let mut points = vec![segments[0][0]];
        for [p0, p1, p2, p3] in segments {
            for step in 1..=16 {
                let t = f64::from(step) / 16.;
                let u = 1. - t;
                let blend = |a: f64, b: f64, c: f64, d: f64| {
                    u * u * u * a + 3. * u * u * t * b + 3. * u * t * t * c + t * t * t * d
                };
                points.push(point(
                    blend(p0.x, p1.x, p2.x, p3.x),
                    blend(p0.y, p1.y, p2.y, p3.y),
                ));
            }
        }
        points
    }

    /// Stroke sample for a drawing tool key (`rectangle`, `ellipse`, `line`,
    /// `arrow`, `triangle`, `diamond`, `star`; anything else is the pen
    /// squiggle). Closed shapes pass `stroke_enabled: false` to hide the
    /// outline, as shipping's `strokeEnabled` does.
    #[must_use]
    pub fn stroke(tool: &str, stroke_width: f64, stroke_enabled: bool) -> Preview {
        let polygon = |kind: ClosedShapeKind| Shape::Path {
            points: kind
                .polygon(point(38., 12.), point(122., 60.))
                .unwrap_or_default(),
            closed: true,
        };
        let shapes = match tool {
            "rectangle" => vec![Shape::RoundedRect {
                rect: rect(38., 16., 84., 40.),
                radius: 6.,
            }],
            "ellipse" => vec![Shape::Ellipse {
                rect: rect(38., 16., 84., 40.),
            }],
            "line" => vec![Shape::Path {
                points: vec![point(28., 50.), point(132., 22.)],
                closed: false,
            }],
            "arrow" => vec![
                Shape::Path {
                    points: vec![point(30., 50.), point(118., 24.)],
                    closed: false,
                },
                Shape::Path {
                    points: vec![point(104., 20.), point(122., 20.), point(122., 38.)],
                    closed: false,
                },
            ],
            "triangle" => vec![polygon(ClosedShapeKind::Triangle)],
            "diamond" => vec![polygon(ClosedShapeKind::Diamond)],
            "star" => vec![polygon(ClosedShapeKind::Star)],
            _ => vec![Shape::Path {
                points: pen_path(),
                closed: false,
            }],
        };
        Preview {
            label: STROKE_LABEL,
            stroke_width: if stroke_enabled {
                (stroke_width * 0.42).clamp(1.75, 12.)
            } else {
                0.
            },
            shapes,
            brush: None,
        }
    }

    /// Erase/Restore brush sample: `8 + (size − 4) / 116 × 22` view-box
    /// radius, opaque to `max(4, (1 − softness / 100) × 72)` %.
    #[must_use]
    pub fn brush(size: f64, softness: f64) -> Preview {
        Preview {
            label: BRUSH_LABEL,
            stroke_width: 0.,
            shapes: Vec::new(),
            brush: Some(Brush {
                center: point(80., 36.),
                radius: 8. + ((size - 4.) / 116.) * 22.,
                hard_stop: ((1. - softness / 100.) * 72.).max(4.) / 100.,
            }),
        }
    }

    /// Where the view box lands inside a `width × height` card interior:
    /// `(scale, left, top)` for `preserveAspectRatio="xMidYMid meet"`.
    #[must_use]
    pub fn fit(width: f64, height: f64) -> (f64, f64, f64) {
        let scale = (width / VIEWBOX[0]).min(height / VIEWBOX[1]).max(0.);
        (
            scale,
            (width - VIEWBOX[0] * scale) / 2.,
            (height - VIEWBOX[1] * scale) / 2.,
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn brush_cursor_matches_shipping_ring_rules() {
        use super::brush_cursor::{self as b, Hover};
        // `removeBgBrushScreenDiameter`: size × max(0.01, scale), at least 1.
        assert_eq!(b::screen_diameter(28., 1.), 28.);
        assert_eq!(b::screen_diameter(28., 0.5), 14.);
        assert_eq!(b::screen_diameter(4., 0.1), 1.);
        assert_eq!(b::screen_diameter(120., 0.), 1.2);
        assert_eq!(b::screen_diameter(28., -3.), 1.);
        assert_eq!(b::screen_diameter(f64::NAN, 1.), 1.);
        assert_eq!(b::hover(true, false, false), Hover::Ring);
        assert_eq!(b::hover(false, false, false), Hover::NotAllowed);
        assert_eq!(b::hover(false, true, false), Hover::Ring);
        assert_eq!(b::hover(true, true, true), Hover::Pan);
        assert_eq!((b::RING_WIDTH, b::RING_RGBA[3]), (1.5, 0.92));
        assert_eq!((b::HALO_RGBA[3], b::INSET_RGBA[3]), (0.55, 0.28));
        assert_eq!(
            (b::ERASE_FILL_RGBA[3], b::RESTORE_FILL_ACCENT_ALPHA),
            (0.04, 0.08)
        );
    }

    #[test]
    fn draw_tool_preview_matches_shipping_geometry() {
        use super::draw_preview::{self as preview, Shape};
        let rectangle = preview::stroke("rectangle", 8., true);
        assert_eq!(rectangle.label, "Stroke preview");
        assert!((rectangle.stroke_width - 3.36).abs() < 1e-9);
        assert!(matches!(rectangle.shapes[0], Shape::RoundedRect { radius, .. } if radius == 6.));
        assert_eq!(preview::stroke("line", 2., true).stroke_width, 1.75);
        assert_eq!(preview::stroke("line", 40., true).stroke_width, 12.);
        assert_eq!(preview::stroke("star", 8., false).stroke_width, 0.);
        assert!(matches!(&preview::stroke("star", 8., true).shapes[0],
            Shape::Path { points, closed: true } if points.len() == 10));
        assert_eq!(preview::stroke("arrow", 8., true).shapes.len(), 2);
        let Shape::Path { points, closed } = &preview::stroke("pen", 8., true).shapes[0] else {
            panic!("pen is a path");
        };
        assert!(!closed);
        assert_eq!(points.first().map(|p| (p.x, p.y)), Some((22., 48.)));
        assert_eq!(points.last().map(|p| (p.x, p.y)), Some((138., 28.)));

        let brush = preview::brush(4., 100.).brush.unwrap();
        assert_eq!((brush.radius, brush.hard_stop), (8., 0.04));
        let brush = preview::brush(120., 0.).brush.unwrap();
        assert_eq!((brush.radius, brush.hard_stop), (30., 0.72));
        assert_eq!(preview::brush(28., 18.).label, "Brush preview");
        assert_eq!(preview::fit(320., 72.), (1., 80., 0.));
    }

    use super::*;
    use serde_json::json;

    fn element(value: serde_json::Value) -> Element {
        serde_json::from_value(value).unwrap()
    }

    fn base(kind: &str, id: &str) -> serde_json::Value {
        json!({"kind": kind, "id": id, "x": 0., "y": 0., "locked": false, "visible": true,
               "opacity": 100., "blendMode": "source-over"})
    }

    #[test]
    fn swatches_match_shipping_palette_copy_and_active_rule() {
        use colors::*;
        assert_eq!(
            SWATCHES,
            [
                "#ff3b5c", "#ff8a22", "#ffd22e", "#36c96b", "#2d9cff", "#8b5cf6", "#111318",
                "#ffffff"
            ]
        );
        assert_eq!(TILE_COUNT, 9);
        assert_eq!(DEFAULT_CANVAS_BACKGROUND, "#f7f7f5");
        assert_eq!(
            swatch_label(STROKE_COLOR, "#ff3b5c"),
            "Stroke color: #ff3b5c"
        );
        assert_eq!(
            background_label(Some("#2d9cff")),
            "Background color: #2d9cff"
        );
        assert_eq!(background_label(None), "Background color: transparent");
        assert!(swatch_active("#FF3B5C", "#ff3b5c"));
        assert!(swatch_active("#ff3b5c80", "#ff3b5c"));
        assert!(!swatch_active("#ff3b5", "#ff3b5c"));
        assert!(!swatch_active("", "#ff3b5c"));
        assert!(!swatch_active("#ffffff", "#ff3b5c"));
        assert!(!swatch_active("é#ff3b5c", "#ff3b5c"));
        assert_eq!(custom_seed("#AABBCC80"), "#aabbcc");
        assert_eq!(custom_seed("#abc"), "#abc");
    }

    #[test]
    fn picker_keeps_alpha_only_where_allowed_and_maps_the_wheel_like_macos() {
        use colors::picker::*;
        let color = Hsva::parse("#33669980").unwrap();
        assert!((color.a - 128. / 255.).abs() < 1e-9);
        assert_eq!(color.hex(true), "#33669980");
        assert_eq!(color.hex(false), "#336699", "opaque fields drop alpha");
        assert_eq!(Hsva::parse("#336699FF").unwrap().hex(true), "#336699");
        assert_eq!(Hsva::parse("#abc").unwrap().hex(true), "#aabbcc");
        assert_eq!(Hsva::parse("#f008").unwrap().hex(true), "#ff000088");
        for bad in ["336699", "#33669", "#3366999", "#gggggg", "#ééé"] {
            assert_eq!(Hsva::parse(bad), None, "{bad}");
        }
        // Black keeps a hue the wheel can still move from.
        let mut picked = Hsva::parse("#000000").unwrap();
        picked.v = 1.;
        picked.pick_wheel(0., -50., 100.);
        assert_eq!(
            picked.hex(true),
            "#bfff80",
            "12 o'clock is hue 90°, half way out"
        );
        picked.pick_wheel(-100., 0., 100.);
        assert_eq!(picked.hex(true), "#00ffff", "9 o'clock is cyan at the rim");
        picked.pick_wheel(300., 0., 100.);
        assert_eq!(picked.hex(true), "#ff0000", "outside the rim clamps to it");
        picked.h = 2. / 3.;
        picked.s = 0.5;
        let (dx, dy) = picked.wheel_offset(100.);
        assert!((dx + 25.).abs() < 1e-9 && (dy - 43.301_270_189).abs() < 1e-6);
        assert_eq!(Hsva::track_value(-4., 10., 200.), 0.);
        assert_eq!(Hsva::track_value(60., 10., 200.), 0.25);
        assert_eq!(width(), 208.);
        assert_eq!(height(false), 236.);
        assert_eq!(height(true), 264.);
        assert_eq!(slider_top(1), 236.);
    }

    #[test]
    fn swatch_grid_follows_css_auto_fill() {
        use colors::*;
        // Background card: 248 - 2 * 12 padding = 224 → six 37.33 px tracks.
        let card = grid(MENU_WIDTH - 24., COMPACT_CELL);
        assert_eq!((card.columns, card.rows), (6, 2));
        assert!((card.cell_width - 224. / 6.).abs() < 1e-9);
        assert_eq!(card.height(6., 4.), 4. + 24. + 6. + 24. + 4.);
        assert_eq!(card.center(0, 6., 4.), (224. / 12., 16.));
        assert_eq!(card.center(6, 6., 4.).1, 4. + 30. + 12.);
        // A 272 pt inspector row: six 44 px minimum cells.
        let panel = grid(272., CELL);
        assert_eq!((panel.columns, panel.rows), (6, 2));
        // Wide rows keep empty auto-fill tracks, so tiles keep their pitch.
        let wide = grid(500., CELL);
        assert_eq!((wide.columns, wide.rows), (9, 1));
        assert!((wide.cell_width - 500. / 11.).abs() < 1e-9);
        // Degenerate widths still lay out one column.
        for width in [0., -5., f64::NAN, 10.] {
            let narrow = grid(width, CELL);
            assert_eq!((narrow.columns, narrow.rows), (1, 9));
            assert!(narrow.cell_width.is_finite() && narrow.cell_width > 0.);
        }
    }

    #[test]
    fn header_hides_history_and_narrows_zoom_at_the_shipping_breakpoint() {
        assert_eq!(
            header_layout(1041.),
            HeaderLayout {
                show_history: true,
                zoom_slider_width: 92.,
                zoom_preset_width: 76.
            }
        );
        for width in [1040., 900., 760.] {
            assert_eq!(
                header_layout(width),
                HeaderLayout {
                    show_history: false,
                    zoom_slider_width: 72.,
                    zoom_preset_width: 72.
                }
            );
        }
    }

    #[test]
    fn rail_and_flyout_use_shipping_labels_order_and_names() {
        let names: Vec<_> = RAIL_TOOLS.iter().map(RailTool::name).collect();
        assert_eq!(
            names,
            [
                "Select & move (V)",
                "Crop (C)",
                "Text (T)",
                "Shapes",
                "Arrow (A)",
                "Freehand (P)",
                "Eraser (B)"
            ]
        );
        let shapes: Vec<_> = SHAPE_TOOLS.iter().map(RailTool::name).collect();
        assert_eq!(
            shapes,
            [
                "Rectangle (R)",
                "Ellipse (O)",
                "Line (L)",
                "Triangle",
                "Diamond (D)",
                "Star (S)"
            ]
        );
        assert_eq!(shapes_tooltip("triangle"), "Shapes · Triangle");
        assert_eq!(shapes_tooltip("unknown"), "Shapes · Rectangle (R)");
        for item in RAIL_TOOLS.iter().chain(SHAPE_TOOLS.iter()) {
            assert!(
                crate::icons::polylines(item.icon).is_some_and(|lines| !lines.is_empty()),
                "{} icon",
                item.icon
            );
        }
        assert_eq!(tool_label("c"), "Crop");
        assert_eq!(tool_label("star"), "Star");
        assert_eq!(tool_label("restore"), "Eraser");
        assert_eq!(tool_label(SHAPES_KEY), "Properties");
    }

    #[test]
    fn zoom_labels_and_offscreen_rule_match_shipping() {
        assert_eq!(zoom_label(100.), "100%");
        assert_eq!(zoom_label(98.94), "98.9%");
        assert_eq!(zoom_label(12.25), "12.3%");
        let viewport = Rect {
            x: 0.,
            y: 0.,
            width: 400.,
            height: 300.,
        };
        let canvas = |x, y| Rect {
            x,
            y,
            width: 200.,
            height: 100.,
        };
        assert!(!canvas_mostly_offscreen(viewport, canvas(100., 100.)));
        assert!(canvas_mostly_offscreen(viewport, canvas(500., 100.)));
        // 4% of 20,000 is 800 square points: a 5×100 sliver is lost, 10×100 is not.
        assert!(canvas_mostly_offscreen(viewport, canvas(395., 100.)));
        assert!(!canvas_mostly_offscreen(viewport, canvas(390., 100.)));
    }

    #[test]
    fn layer_rows_follow_shipping_names_and_kinds() {
        let mut image = base("image", "bg");
        image.as_object_mut().unwrap().extend(
            json!({"source": "background", "src": "", "name": "Screenshot", "width": 1.,
                   "height": 1., "naturalWidth": 1., "naturalHeight": 1.})
            .as_object()
            .unwrap()
            .clone(),
        );
        let background = element(image.clone());
        assert_eq!(layer_name(&background), "Screenshot");
        assert_eq!(layer_kind(&background), "Background");
        assert_eq!(layer_icon(&background), "image");
        image["locked"] = json!(true);
        assert_eq!(layer_kind(&element(image.clone())), "Locked background");
        assert_eq!(lock_label(&element(image.clone())), "Unlock Screenshot");
        image["source"] = json!("imported");
        assert_eq!(layer_kind(&element(image)), "Image");

        let mut shape = base("shape", "s");
        shape.as_object_mut().unwrap().extend(
            json!({"shape": "rectangle", "endX": 1., "endY": 1., "controls": [],
                   "style": {"color": "#fff", "fill": null, "strokeWidth": 1.}})
            .as_object()
            .unwrap()
            .clone(),
        );
        let shape = element(shape);
        assert_eq!(
            (layer_name(&shape), layer_kind(&shape)),
            ("Rectangle".into(), "Shape")
        );
        assert_eq!(visibility_label(&shape), "Hide Rectangle");
        assert_eq!(menu_label(&shape), "Layer settings for Rectangle");

        let mut path = base("path", "p");
        path.as_object_mut().unwrap().extend(
            json!({"points": [], "style": {"color": "#fff", "fill": null, "strokeWidth": 1.}})
                .as_object()
                .unwrap()
                .clone(),
        );
        let path = element(path);
        assert_eq!(
            (layer_name(&path), layer_kind(&path)),
            ("Freehand drawing".into(), "Drawing")
        );
    }

    #[test]
    fn text_layers_show_their_trimmed_first_line_up_to_42_characters() {
        let text = |value: &str| {
            let mut text = base("text", "t");
            text.as_object_mut().unwrap().extend(
                json!({"text": value, "fontSize": 20., "width": 10., "fontFamily": "sans",
                       "bold": false, "italic": false, "align": "left", "color": "#fff",
                       "background": null, "outlined": false, "roundedBackground": false})
                .as_object()
                .unwrap()
                .clone(),
            );
            element(text)
        };
        assert_eq!(layer_name(&text("  Hello\nworld ")), "Hello");
        assert_eq!(layer_name(&text("   ")), "Text");
        assert_eq!(layer_name(&text(&"é".repeat(60))).chars().count(), 42);
        assert_eq!(element_label(&text("Hello")), "Text");
        assert_eq!(layer_kind(&text("Hello")), "Text");
    }
}
