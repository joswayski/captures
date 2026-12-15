//! Shipping design tokens (`shared/design.css`, `shared/themes.css`), generated
//! at build time by `apps/native/prepare.mjs` into `resources/tokens.json`.
use std::collections::BTreeMap;

use gtk::gdk;
use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub struct Shadow {
    x: f32,
    y: f32,
    blur: f32,
    spread: f32,
    color: [f32; 4],
}

#[derive(Clone, Deserialize)]
pub struct Tokens {
    colors: BTreeMap<String, [f32; 4]>,
    numbers: BTreeMap<String, f32>,
    #[serde(default)]
    easings: BTreeMap<String, [f64; 4]>,
    #[serde(default)]
    shadows: BTreeMap<String, Vec<Shadow>>,
    #[serde(default)]
    raw: BTreeMap<String, String>,
}

impl Tokens {
    /// The `{appearance}-{theme}` variant as a shared handle, avoiding
    /// deep-cloning the token maps on every paint.
    pub fn shared(appearance: &str, theme: &str) -> std::rc::Rc<Tokens> {
        thread_local! {
            // Parsed once: Preferences' theme swatches ask for a variant in
            // their draw functions.
            static ALL: BTreeMap<String, std::rc::Rc<Tokens>> =
                serde_json::from_str::<BTreeMap<String, Tokens>>(include_str!(
                    "../resources/tokens.json"
                ))
                .expect("build-generated tokens")
                .into_iter()
                .map(|(k, v)| (k, std::rc::Rc::new(v)))
                .collect();
        }
        ALL.with(|all| {
            all.get(&format!("{appearance}-{theme}"))
                .or_else(|| all.get(&format!("{appearance}-mustard")))
                .expect("mustard tokens")
                .clone()
        })
    }

    /// The `{appearance}-{theme}` variant, such as `light-mustard`.
    pub fn variant(appearance: &str, theme: &str) -> Tokens {
        (*Self::shared(appearance, theme)).clone()
    }

    /// The look `settings` asks for: `appearance` (`light` or `dark`, with
    /// System following GTK's dark preference), the accent theme, and the
    /// derived palette for Custom. `forced` overrides the appearance.
    pub fn for_settings(
        settings: &captures_settings::AppSettings,
        forced: Option<&str>,
    ) -> (String, Tokens) {
        use captures_settings::Appearance;
        let appearance = forced.map(str::to_owned).unwrap_or_else(|| {
            let dark = crate::system_look::prefers_dark();
            match settings.appearance {
                Appearance::Light => "light".into(),
                Appearance::Dark => "dark".into(),
                _ if dark => "dark".into(),
                _ => "light".into(),
            }
        });
        let theme = serde_json::to_value(settings.theme)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "mustard".into());
        let mut tokens = Tokens::variant(&appearance, &theme);
        if theme == "custom" {
            let custom = &settings.custom_theme;
            if let Ok(colors) = captures_settings::theme::custom_colors(
                &custom.accent,
                &custom.signal,
                appearance == "light",
            ) {
                tokens.colors.extend(colors);
            }
        }
        (appearance, tokens)
    }

    pub fn number(&self, name: &str) -> f32 {
        debug_assert!(
            self.numbers.contains_key(name),
            "missing number token {name}"
        );
        self.numbers.get(name).copied().unwrap_or(0.0)
    }

    pub fn rgba(&self, name: &str) -> gdk::RGBA {
        debug_assert!(self.colors.contains_key(name), "missing color token {name}");
        let [r, g, b, a] = self
            .colors
            .get(name)
            .copied()
            .unwrap_or([0.0, 0.0, 0.0, 1.0]);
        gdk::RGBA::new(r, g, b, a)
    }

    pub fn easing(&self, name: &str) -> [f64; 4] {
        debug_assert!(
            self.easings.contains_key(name),
            "missing easing token {name}"
        );
        self.easings
            .get(name)
            .copied()
            .unwrap_or([0.0, 0.0, 1.0, 1.0])
    }

    /// A color as GTK CSS.
    pub fn css(&self, name: &str) -> String {
        debug_assert!(self.colors.contains_key(name), "missing color token {name}");
        css_rgba(
            self.colors
                .get(name)
                .copied()
                .unwrap_or([0.0, 0.0, 0.0, 1.0]),
        )
    }

    pub fn color_css(&self, name: &str) -> Option<String> {
        self.colors.get(name).copied().map(css_rgba)
    }

    /// A token's CSS source text, such as `16px` or `140ms`.
    pub fn raw(&self, name: &str) -> Option<&str> {
        self.raw.get(name).map(String::as_str)
    }

    /// A `box-shadow` token as GTK CSS, first layer on top.
    pub fn shadow_css(&self, name: &str) -> String {
        debug_assert!(
            self.shadows.contains_key(name),
            "missing shadow token {name}"
        );
        self.shadows
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|s| {
                format!(
                    "{}px {}px {}px {}px {}",
                    s.x,
                    s.y,
                    s.blur,
                    s.spread,
                    css_rgba(s.color)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A `box-shadow` token's layers as `(x, y, blur, spread, color)`, for
    /// GtkSnapshot outset shadows.
    pub fn shadow(&self, name: &str) -> Vec<(f32, f32, f32, f32, gdk::RGBA)> {
        self.shadows[name]
            .iter()
            .map(|s| {
                let [r, g, b, a] = s.color;
                (s.x, s.y, s.blur, s.spread, gdk::RGBA::new(r, g, b, a))
            })
            .collect()
    }

    /// An em-based token (`tracking-tight`) in pixels at `size`.
    pub fn em(&self, name: &str, size: f32) -> f32 {
        let value = self.raw.get(name).map(String::as_str).unwrap_or("0em");
        value.trim_end_matches("em").parse::<f32>().unwrap_or(0.) * size
    }
}

/// The tokens an open window draws with, read at draw time so a look change
/// (appearance or accent in Preferences) can swap them in place.
#[derive(Clone)]
pub struct LiveTokens(std::rc::Rc<std::cell::RefCell<std::rc::Rc<Tokens>>>);

impl LiveTokens {
    pub fn new(tokens: std::rc::Rc<Tokens>) -> Self {
        Self(std::rc::Rc::new(std::cell::RefCell::new(tokens)))
    }

    pub fn get(&self) -> std::rc::Rc<Tokens> {
        self.0.borrow().clone()
    }

    pub fn set(&self, tokens: std::rc::Rc<Tokens>) {
        *self.0.borrow_mut() = tokens;
    }
}

/// Queue a redraw of `widget` and everything under it, for snapshot-drawn
/// parts after [`LiveTokens::set`]; CSS-styled widgets follow the provider.
pub fn redraw_tree(widget: &gtk::Widget) {
    use gtk::prelude::*;
    widget.queue_draw();
    let mut child = widget.first_child();
    while let Some(current) = child {
        redraw_tree(&current);
        child = current.next_sibling();
    }
}

fn css_rgba([r, g, b, a]: [f32; 4]) -> String {
    format!(
        "rgba({},{},{},{})",
        (r * 255.).round(),
        (g * 255.).round(),
        (b * 255.).round(),
        a
    )
}

impl captures_app::motion::MotionTokens for Tokens {
    fn duration_ms(&self, token: &str) -> Option<f64> {
        self.raw(token)?.trim().strip_suffix("ms")?.parse().ok()
    }

    fn easing(&self, token: &str) -> Option<[f64; 4]> {
        self.easings.get(token).copied()
    }
}
