//! `measureText`: how wide text is when Solo paints it.
//!
//! It shapes with the app's own GPUI text system, so the width matches a
//! `<text>` or a data-grid cell in the same font, kerning and fallback fonts
//! included. GPUI's `TextSystem` is `Send + Sync`, so the JS thread (the app
//! Worker on macOS) shapes directly instead of waiting on the UI thread.

use std::sync::{Arc, Mutex};

use gpui::{px, Font, FontStyle, Hsla, Pixels, TextRun, TextSystem, WindowTextSystem};
use napi::bindgen_prelude::Either;
use napi::{Error, Result};
use napi_derive::napi;

use crate::style::FontWeightValue;

/// The running app's text system: the live app's, or the test renderer's.
static TEXT_SYSTEM: Mutex<Option<Arc<TextSystem>>> = Mutex::new(None);

/// GPUI's default font size, 1rem.
const DEFAULT_FONT_SIZE: f64 = 16.0;

/// Called wherever a GPUI app starts, before any JS can measure.
pub(crate) fn init(cx: &gpui::App) {
    *TEXT_SYSTEM.lock().unwrap() = Some(cx.text_system().clone());
}

/// The font to measure in, with the same meaning as the style properties.
/// A missing field takes GPUI's default, as a `<text>` without that style.
#[napi(object)]
#[derive(Default)]
pub struct TextFont {
    pub font_family: Option<String>,
    pub font_size: Option<f64>,
    pub font_weight: Option<Either<f64, String>>,
    /// `"italic"` or `"normal"`.
    pub font_style: Option<String>,
}

/// The width of each string in `texts`, in logical pixels, painted on one
/// line in `font`. A string with newlines measures its widest line.
#[napi]
pub fn measure_text(texts: Vec<String>, font: Option<TextFont>) -> Result<Vec<f64>> {
    let text_system = TEXT_SYSTEM
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| Error::from_reason("measureText needs a running Solo app"))?;
    let font = font.unwrap_or_default();
    let size = font.font_size.unwrap_or(DEFAULT_FONT_SIZE);
    if !size.is_finite() || size <= 0.0 {
        return Err(Error::from_reason(format!("measureText: fontSize must be positive, got {size}")));
    }
    let gpui_font = to_gpui_font(&font);
    // A fresh layout cache per call: the shaper is dropped with its layouts.
    let shaper = WindowTextSystem::new(text_system);
    Ok(texts
        .iter()
        .map(|text| {
            text.split('\n')
                .map(|line| line_width(&shaper, line, &gpui_font, px(size as f32)))
                .fold(0.0, f64::max)
        })
        .collect())
}

fn to_gpui_font(font: &TextFont) -> Font {
    let base = gpui::TextStyle::default().font();
    Font {
        family: font
            .font_family
            .as_deref()
            .map(crate::font_family::resolve)
            .unwrap_or(base.family.clone()),
        weight: font
            .font_weight
            .as_ref()
            .map(|weight| {
                crate::renderer::parse_font_weight(&match weight {
                    Either::A(number) => FontWeightValue::Num(*number),
                    Either::B(name) => FontWeightValue::Str(name.clone()),
                })
            })
            .unwrap_or(base.weight),
        style: match font.font_style.as_deref() {
            Some("italic") => FontStyle::Italic,
            _ => base.style,
        },
        ..base
    }
}

fn line_width(shaper: &WindowTextSystem, line: &str, font: &Font, size: Pixels) -> f64 {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.is_empty() {
        return 0.0;
    }
    let run = TextRun {
        len: line.len(),
        font: font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let layout = shaper.layout_line(line, size, &[run], None);
    f64::from(f32::from(layout.width))
}

