//! Shipping editor paragraph, auto-width and interaction rules.
//!
//! Paint and worker-owned interactions use explicit font measurement. The
//! UTF-16 estimate remains available for fontless callers and legacy paint pivots.

use serde::Serialize;

use crate::editor::{
    ElementStyle, Point, Rect, ResizeHandle, TextElement, annotation_drop_shadow_pad,
};

/// Named shipping treatments. Hosts stage these fields, preserving an existing
/// plate color and all content, size, alignment, shadow and geometry fields.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStylePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub font_family: &'static str,
    pub background: Option<&'static str>,
    pub outlined: bool,
    pub rounded_background: bool,
}

pub const TEXT_STYLE_PRESETS: [TextStylePreset; 7] = [
    TextStylePreset {
        id: "standard",
        label: "Standard",
        font_family: "sans",
        background: None,
        outlined: false,
        rounded_background: false,
    },
    TextStylePreset {
        id: "rounded",
        label: "Rounded",
        font_family: "rounded",
        background: None,
        outlined: false,
        rounded_background: false,
    },
    TextStylePreset {
        id: "outlined",
        label: "Outlined",
        font_family: "sans",
        background: None,
        outlined: true,
        rounded_background: false,
    },
    TextStylePreset {
        id: "mono",
        label: "Mono",
        font_family: "mono",
        background: None,
        outlined: false,
        rounded_background: false,
    },
    TextStylePreset {
        id: "box",
        label: "Box",
        font_family: "sans",
        background: Some("#111318"),
        outlined: false,
        rounded_background: false,
    },
    TextStylePreset {
        id: "mono-box",
        label: "Mono Box",
        font_family: "mono",
        background: Some("#111318"),
        outlined: false,
        rounded_background: false,
    },
    TextStylePreset {
        id: "rounded-box",
        label: "Rounded Box",
        font_family: "rounded",
        background: Some("#111318"),
        outlined: false,
        rounded_background: true,
    },
];

/// Shipping `textStylePreset`: the named treatment a text layer's Text style
/// picker shows for its family, plate and outline.
#[must_use]
pub fn text_style_preset_id(
    font_family: &str,
    has_background: bool,
    outlined: bool,
    rounded_background: bool,
) -> &'static str {
    match (font_family, has_background) {
        _ if outlined && !has_background => "outlined",
        (_, true) if rounded_background => "rounded-box",
        ("mono", true) => "mono-box",
        (_, true) => "box",
        ("rounded", false) => "rounded",
        ("mono", false) => "mono",
        _ => "standard",
    }
}

/// Shipping font family select (`ScreenshotEditor.tsx` text properties):
/// draft font keys in menu order with their visible labels. Pinned asset names
/// such as "Liberation Sans" are never shown for these keys.
pub const FONT_FAMILY_LABELS: [(&str, &str); 4] = [
    ("sans", "Sans serif"),
    ("serif", "Serif"),
    ("mono", "Monospace"),
    ("rounded", "Nunito"),
];

/// Font menu rows for a draft's pinned families (`key -> asset name`): the
/// shipping keys first, in shipping order and with shipping labels, then any
/// other pinned key under its asset name. Keys the draft lacks are omitted.
#[must_use]
pub fn font_family_options(
    available: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let known = FONT_FAMILY_LABELS
        .iter()
        .filter(|(key, _)| available.contains_key(*key))
        .map(|(key, label)| ((*key).to_owned(), (*label).to_owned()));
    let other = available
        .iter()
        .filter(|(key, _)| !FONT_FAMILY_LABELS.iter().any(|(known, _)| known == key))
        .map(|(key, name)| (key.clone(), name.clone()));
    known.chain(other).collect()
}

#[derive(Debug, PartialEq, Serialize)]
pub struct TextRow {
    pub text: String,
    /// Logical left edge after alignment; ink bearings are applied separately.
    pub x: f64,
    /// Top of the 1.25-em line box, not its baseline.
    pub y: f64,
    pub advance: f64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct TextPlate {
    pub bounds: Rect,
    pub radius: f64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct TextLayout {
    pub rows: Vec<TextRow>,
    pub content: Rect,
    pub plate: Option<TextPlate>,
}

fn minimum_width(size: f64) -> f64 {
    8_f64.max((size * 0.5).round())
}

// ECMAScript \s/trim, deliberately not Rust's Unicode White_Space property:
// BOM is whitespace here and NEXT LINE (U+0085) is not.
fn whitespace(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn is_blank(text: &str) -> bool {
    text.trim_matches(whitespace).is_empty()
}

fn validate(element: &TextElement) -> Result<(), String> {
    if element.text.len() > 4096 {
        return Err("Text paragraphs support at most 4096 UTF-8 bytes.".into());
    }
    if !element.font_size.is_finite() || element.font_size <= 0. || element.font_size > 512. {
        return Err("Text size must be greater than zero and at most 512.".into());
    }
    if !element.base.x.is_finite() || !element.base.y.is_finite() || !element.width.is_finite() {
        return Err("Text box geometry must be finite.".into());
    }
    if !matches!(element.align.as_str(), "left" | "center" | "right") {
        return Err("Unsupported text alignment.".into());
    }
    Ok(())
}

fn advance(
    text: &str,
    measure: &mut impl FnMut(&str) -> Result<f64, String>,
) -> Result<f64, String> {
    let value = measure(if text.is_empty() { " " } else { text })?;
    if !value.is_finite() || value < 0. {
        return Err("Text measurement must be finite and nonnegative.".into());
    }
    Ok(value)
}

fn wrap(
    text: &str,
    width: f64,
    measure: &mut impl FnMut(&str) -> Result<f64, String>,
) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut remaining = paragraph;
        let mut current = String::new();
        while let Some(first) = remaining.chars().next() {
            let is_space = whitespace(first);
            let end = remaining
                .find(|c| whitespace(c) != is_space)
                .unwrap_or(remaining.len());
            let token = &remaining[..end];
            remaining = &remaining[end..];
            if is_space {
                if !current.is_empty() {
                    current.push_str(token);
                }
                continue;
            }
            let mut pieces: Vec<String> = Vec::new();
            if advance(token, measure)? <= width {
                let prev_len = current.len();
                current.push_str(token);
                if prev_len > 0 && advance(&current, measure)? > width {
                    current.truncate(prev_len);
                    lines.push(current.trim_end_matches(whitespace).to_owned());
                    current.clear();
                    current.push_str(token);
                }
                continue;
            }
            // The shipping implementation breaks oversized tokens by Unicode
            // scalars, not bytes, UTF-16 code units or grapheme clusters.
            let char_ends: Vec<usize> = token
                .char_indices()
                .map(|(idx, ch)| idx + ch.len_utf8())
                .collect();
            if char_ends.len() > 16 {
                let mut start_idx = 0;
                let mut start_byte = 0;
                while start_idx < char_ends.len() {
                    let rest = &token[start_byte..];
                    if start_idx + 1 == char_ends.len() || advance(rest, measure)? <= width {
                        pieces.push(rest.to_owned());
                        break;
                    }
                    let mut fit = start_idx + 1;
                    let mut lo = start_idx + 2;
                    let mut hi = char_ends.len();
                    while lo < hi {
                        let mid = lo + (hi - lo) / 2;
                        if advance(&token[start_byte..char_ends[mid - 1]], measure)? <= width {
                            fit = mid;
                            lo = mid + 1;
                        } else {
                            hi = mid;
                        }
                    }
                    let end_byte = char_ends[fit - 1];
                    pieces.push(token[start_byte..end_byte].to_owned());
                    start_idx = fit;
                    start_byte = end_byte;
                }
            } else {
                let mut piece = String::new();
                for c in token.chars() {
                    let prev_len = piece.len();
                    piece.push(c);
                    if prev_len > 0 && advance(&piece, measure)? > width {
                        piece.truncate(prev_len);
                        pieces.push(std::mem::take(&mut piece));
                        piece.push(c);
                    }
                }
                pieces.push(piece);
            }
            for piece in pieces {
                let prev_len = current.len();
                current.push_str(&piece);
                if prev_len > 0 && advance(&current, measure)? > width {
                    current.truncate(prev_len);
                    lines.push(current.trim_end_matches(whitespace).to_owned());
                    current = piece;
                }
            }
        }
        lines.push(current.trim_end_matches(whitespace).to_owned());
    }
    Ok(lines)
}

fn lines(
    element: &TextElement,
    width: f64,
    measure: &mut impl FnMut(&str) -> Result<f64, String>,
) -> Result<Vec<String>, String> {
    if element.uses_auto_width() {
        Ok(element.text.split('\n').map(str::to_owned).collect())
    } else {
        wrap(&element.text, width, measure)
    }
}

/// Compute wrapped paint rows and an optional plate. Measurements must use the
/// same face/style as rasterization. A glyph wider than the box is not discarded.
pub fn layout(
    element: &TextElement,
    mut measure: impl FnMut(&str) -> Result<f64, String>,
) -> Result<TextLayout, String> {
    validate(element)?;
    // Preserve drawText's unrounded paint minimum; wrapTextLines separately uses
    // the rounded eight-pixel minimum. They differ for narrow/fractional boxes.
    let width = element.width.max(element.font_size * 0.5);
    let lines = lines(
        element,
        width.max(minimum_width(element.font_size)),
        &mut measure,
    )?;
    let line_height = element.font_size * 1.25;
    let content = Rect {
        x: element.base.x,
        y: element.base.y,
        width,
        height: lines.len() as f64 * line_height,
    };
    let mut rows = Vec::with_capacity(lines.len());
    for (index, text) in lines.into_iter().enumerate() {
        let advance = advance(&text, &mut measure)?;
        let offset = match element.align.as_str() {
            "center" => (width - advance) / 2.,
            "right" => width - advance,
            _ => 0.,
        };
        let x = content.x + offset;
        if !x.is_finite() {
            return Err("Aligned text box geometry must be finite.".into());
        }
        rows.push(TextRow {
            text,
            x,
            y: content.y + index as f64 * line_height,
            advance,
        });
    }
    let plate = element
        .background
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(|_| {
            let pad_x = element.font_size * 0.36;
            let pad_y = element.font_size * 0.22;
            let bounds = Rect {
                x: content.x - pad_x,
                y: content.y - pad_y,
                width: content.width + pad_x * 2.,
                height: content.height + pad_y * 2.,
            };
            let shortest = bounds.width.min(bounds.height);
            TextPlate {
                bounds,
                radius: if element.rounded_background {
                    (shortest * 0.28)
                        .min(element.font_size * 0.34)
                        .min(shortest / 2.)
                } else {
                    0.
                },
            }
        });
    Ok(TextLayout {
        rows,
        content,
        plate,
    })
}

fn fitted_width(
    text: &str,
    size: f64,
    measure: &mut impl FnMut(&str) -> Result<f64, String>,
) -> Result<f64, String> {
    let mut widest = 0_f64;
    for line in text.split('\n') {
        widest = widest.max(advance(line, measure)?);
    }
    if widest <= 0. {
        widest = advance(" ", measure)?;
    }
    Ok(minimum_width(size).max((widest + size * 0.35).ceil()))
}

// JavaScript text.length counts UTF-16 code units, even though hard wrapping
// splits oversized tokens by Unicode scalars. Keep these two rules distinct.
fn estimate(text: &str, size: f64) -> Result<f64, String> {
    Ok(text.encode_utf16().count().max(1) as f64 * size * 0.56)
}

/// Project text onto the shared annotation shadow rules. `size` may be the
/// candidate font size during a resize, rather than the authored size.
/// Shipping `textDropShadowReferenceSize`: the stroke width that scales a
/// text label's default shadow from its type size until customized.
#[must_use]
pub fn drop_shadow_reference_size(font_size: f64) -> f64 {
    (font_size * 0.22).max(4.)
}

/// Shipping `textDropShadowStyle` for the new-text defaults: the drawing
/// defaults' shadow toggle and custom style, with defaults scaled from type size.
#[must_use]
pub fn new_text_shadow_style(defaults: &ElementStyle, font_size: f64) -> ElementStyle {
    ElementStyle {
        fill: None,
        stroke_width: drop_shadow_reference_size(font_size),
        stroke_enabled: None,
        ..defaults.clone()
    }
}

pub fn shadow_style(element: &TextElement, size: f64) -> ElementStyle {
    ElementStyle {
        color: element.color.clone(),
        fill: None,
        stroke_width: drop_shadow_reference_size(size),
        stroke_enabled: None,
        drop_shadow: element.drop_shadow,
        drop_shadow_style: element.drop_shadow_style.clone(),
        extra: Default::default(),
    }
}

pub(crate) fn interaction_pad(element: &TextElement, size: f64) -> Point {
    let shadow = annotation_drop_shadow_pad(&shadow_style(element, size));
    let plate = element
        .background
        .as_deref()
        .is_some_and(|color| !color.is_empty());
    Point {
        x: shadow + if plate { size * 0.36 } else { 0. },
        y: shadow + if plate { size * 0.22 } else { 0. },
    }
}

/// Unrotated shipping interaction bounds, including plate/shadow padding.
/// Fixed-width text uses estimated wrapping; auto-width splits only at newlines.
pub fn selection_bounds(element: &TextElement) -> Result<Rect, String> {
    validate(element)?;
    let width = element.width.max(minimum_width(element.font_size));
    let rows = lines(element, width, &mut |line| {
        estimate(line, element.font_size)
    })?;
    let pad = interaction_pad(element, element.font_size);
    Ok(Rect {
        x: element.base.x - pad.x,
        y: element.base.y - pad.y,
        width: width + pad.x * 2.,
        height: rows.len() as f64 * element.font_size * 1.25 + pad.y * 2.,
    })
}

/// Map a text layer between selection boxes. Side grips (or a width-only
/// change without a grip) set a wrapping column at the same type size, never
/// narrower than the longest word, and make the box fixed-width. Corners and
/// top/bottom grips scale type and column together by height, so every line
/// keeps its breaks and auto-width labels stay auto-width. A click preserves
/// the original element. `measure` returns one line's advance at the
/// element's current size.
pub fn resize(
    element: &TextElement,
    initial: Rect,
    next: Rect,
    handle: Option<ResizeHandle>,
    mut measure: impl FnMut(&str) -> Result<f64, String>,
) -> Result<TextElement, String> {
    validate(element)?;
    if ![
        initial.width,
        initial.height,
        next.x,
        next.y,
        next.width,
        next.height,
    ]
    .into_iter()
    .all(f64::is_finite)
        || next.width <= 0.
        || next.height <= 0.
    {
        return Err("Text resize requires finite, positive bounds.".into());
    }
    if initial == next {
        return Ok(element.clone());
    }
    let scale_y = next.height / initial.height.max(1.);
    let mut resized = element.clone();
    let column = match handle {
        Some(handle) => matches!(handle, ResizeHandle::E | ResizeHandle::W),
        None => (scale_y - 1.).abs() < 0.001,
    };
    if column {
        let size = element.font_size;
        let pad = interaction_pad(element, size);
        let mut longest_word = 0_f64;
        for word in element
            .text
            .split(whitespace)
            .filter(|word| !word.is_empty())
        {
            longest_word = longest_word.max(advance(word, &mut measure)?);
        }
        resized.base.x = next.x + pad.x;
        resized.base.y = next.y + pad.y;
        resized.width = minimum_width(size)
            .max(longest_word.ceil())
            .max(next.width - pad.x * 2.);
        resized.auto_width = Some(false);
    } else {
        let size = (element.font_size * scale_y.max(0.05))
            .round()
            .clamp(8., 512.);
        let pad = interaction_pad(element, size);
        resized.font_size = size;
        resized.base.x = next.x + pad.x;
        resized.base.y = next.y + pad.y;
        resized.width = minimum_width(size).max(element.width * size / element.font_size);
    }
    validate(&resized)?;
    Ok(resized)
}

/// Fontless resize for callers without shaping, using the UTF-16 estimate.
pub(crate) fn resize_estimated(
    element: &TextElement,
    initial: Rect,
    next: Rect,
    handle: Option<ResizeHandle>,
) -> Result<TextElement, String> {
    resize(element, initial, next, handle, |line| {
        estimate(line, element.font_size)
    })
}

/// Fit an auto-width element while preserving every unrelated document field.
/// While editing, blank text retains the shipping eight-em composing field.
pub fn fit_auto_width(
    element: &TextElement,
    editing: bool,
    mut measure: impl FnMut(&str) -> Result<f64, String>,
) -> Result<TextElement, String> {
    if !element.uses_auto_width() {
        return Ok(element.clone());
    }
    validate(element)?;
    let minimum = minimum_width(element.font_size);
    let width = if editing && is_blank(&element.text) {
        minimum.max((element.font_size * 8.).round())
    } else {
        fitted_width(&element.text, element.font_size, &mut measure)?
    };
    let delta = width - element.width;
    let mut fitted = element.clone();
    if delta.abs() >= 0.5 {
        fitted.base.x -= match element.align.as_str() {
            "center" => delta / 2.,
            "right" => delta,
            _ => 0.,
        };
    }
    fitted.width = width;
    if !fitted.width.is_finite() || !fitted.base.x.is_finite() {
        return Err("Fitted text box geometry must be finite.".into());
    }
    Ok(fitted)
}

/// Shipping `.screenshot-inline-text-frame` / `inlineTextLayout`: where a
/// host draws the text it is typing, in unscaled document units. The frame is
/// the painted plate or glyph box (`textLayoutBounds`, shadow excluded) and
/// rotates about its centre, like the canvas paint. Hosts scale it by the
/// display scale, sizing the composing frame to content plus padding.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InlineEditorLayout {
    pub frame: Rect,
    /// Textarea padding: plate inset plus the optical-centre nudge
    /// (`TEXT_OPTICAL_CENTER_NUDGE_RATIO`), top/right/bottom/left.
    pub padding: [f64; 4],
    /// Radians, clockwise in the y-down document, about the frame centre.
    pub rotation: f64,
    /// `TEXT_LINE_HEIGHT_RATIO` × font size.
    pub line_height: f64,
    /// Rounded Box corner radius, or 0.
    pub plate_radius: f64,
    /// `textOutlineWidth` for outlined labels, else 0.
    pub outline_width: f64,
    /// Auto-width labels grow instead of wrapping (`white-space: pre`).
    pub auto_width: bool,
}

/// Fontless compatibility geometry for the host-drawn inline text editor.
pub fn inline_editor_layout(element: &TextElement) -> Result<InlineEditorLayout, String> {
    inline_editor_layout_with(element, &mut selection_bounds)
}

pub fn inline_editor_layout_with(
    element: &TextElement,
    measure: &mut crate::editor::TextMeasurer<'_>,
) -> Result<InlineEditorLayout, String> {
    validate(element)?;
    let size = element.font_size;
    let bounds = measure(element)?;
    let pad = interaction_pad(element, size);
    let width = bounds.width - 2. * pad.x;
    let line_height = size * 1.25;
    let content_height = bounds.height - 2. * pad.y;
    let plate = element
        .background
        .as_deref()
        .is_some_and(|color| !color.is_empty());
    let (pad_x, pad_y) = if plate {
        (size * 0.36, size * 0.22)
    } else {
        (0., 0.)
    };
    let mut frame = Rect {
        x: element.base.x - pad_x,
        y: element.base.y - pad_y,
        width: width + pad_x * 2.,
        height: content_height + pad_y * 2.,
    };
    // Hosts rotate inline controls about their own center. Place that center
    // on the measured box's world center without changing the saved paint pivot.
    let center = crate::editor::rect_center(frame);
    let pivot = crate::editor::rect_center(selection_bounds(element)?);
    let world = crate::editor::rotate_point(center, pivot, element.base.rotation());
    frame.x += world.x - center.x;
    frame.y += world.y - center.y;
    let optical = size * 0.07;
    let shortest = frame.width.min(frame.height);
    let plate_radius = if plate && element.rounded_background && shortest > 0. {
        (shortest * 0.28).min(size * 0.34).min(shortest / 2.)
    } else {
        0.
    };
    let rotation = element.base.rotation();
    if !rotation.is_finite() {
        return Err("Text rotation must be finite.".into());
    }
    Ok(InlineEditorLayout {
        frame,
        padding: [pad_y + optical, pad_x, (pad_y - optical).max(0.), pad_x],
        rotation,
        line_height,
        plate_radius,
        outline_width: if element.outlined {
            (size * 0.08).max(1.5)
        } else {
            0.
        },
        auto_width: element.uses_auto_width(),
    })
}
