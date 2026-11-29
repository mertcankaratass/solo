use serde::{Deserialize, Deserializer, Serialize};

/// Font weight value — accepts both CSS strings ("bold", "700") and numbers (700).
/// JS style objects commonly use both `fontWeight: "bold"` and `fontWeight: 700`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FontWeightValue {
    Num(f64),
    Str(String),
}

/// A CSS colour string, parsed once when the style arrives so painting does
/// not re-parse it every frame. Derefs to the source string.
#[derive(Debug, Clone, PartialEq)]
pub struct Color {
    source: String,
    rgba: Option<u32>,
}

impl Color {
    /// `0xRRGGBBAA`, or `None` when the source is not a colour Solo parses.
    pub fn hex(&self) -> Option<u32> {
        self.rgba
    }

    /// A colour from `0xRRGGBBAA`, for values computed natively.
    pub fn from_rgba(rgba: u32) -> Self {
        Self {
            source: format!("#{rgba:08x}"),
            rgba: Some(rgba),
        }
    }
}

impl From<String> for Color {
    fn from(source: String) -> Self {
        let rgba = parse_color_hex(&source);
        Self { source, rgba }
    }
}

impl std::ops::Deref for Color {
    type Target = str;
    fn deref(&self) -> &str {
        &self.source
    }
}

impl Serialize for Color {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.source)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

/// One colour stop in a CSS `linear-gradient(...)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GradientStop {
    /// `0xRRGGBBAA`
    pub rgba: u32,
    /// Stop position in `0.0..=1.0`.
    pub percentage: f32,
}

/// A parsed two-stop linear gradient (matching GPUI's `linear_gradient`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinearGradient {
    /// Angle in degrees (`0.0..360.0`), CSS convention (`0deg` = to top, `90deg` = to right).
    pub angle: f32,
    pub from: GradientStop,
    pub to: GradientStop,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParsedBackground {
    Color(u32),
    LinearGradient(LinearGradient),
    Invalid,
}

/// A CSS `background` value: solid colour or `linear-gradient(...)`, parsed
/// once when the style arrives. Unparseable values log a warning instead of
/// being silently dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundValue {
    source: String,
    parsed: ParsedBackground,
}

impl BackgroundValue {
    pub fn parsed(&self) -> ParsedBackground {
        self.parsed
    }

    pub fn is_gradient(&self) -> bool {
        matches!(self.parsed, ParsedBackground::LinearGradient(_))
    }

    pub fn has_opaque_fill(&self) -> bool {
        match self.parsed {
            ParsedBackground::Color(hex) => hex & 0xFF > 0,
            ParsedBackground::LinearGradient(g) => (g.from.rgba & 0xFF > 0) || (g.to.rgba & 0xFF > 0),
            ParsedBackground::Invalid => false,
        }
    }
}

impl From<String> for BackgroundValue {
    fn from(source: String) -> Self {
        let parsed = if let Some(hex) = parse_color_hex(&source) {
            ParsedBackground::Color(hex)
        } else if let Some(gradient) = parse_linear_gradient(&source) {
            ParsedBackground::LinearGradient(gradient)
        } else {
            log::warn!("Unparseable background value: {:?}", source);
            ParsedBackground::Invalid
        };
        Self { source, parsed }
    }
}

impl Serialize for BackgroundValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.source)
    }
}

impl<'de> Deserialize<'de> for BackgroundValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

/// One box-shadow layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoxShadowDesc {
    pub color: Color,
    #[serde(default)]
    pub offset_x: f64,
    #[serde(default)]
    pub offset_y: f64,
    #[serde(default)]
    pub blur: f64,
    #[serde(default)]
    pub spread: f64,
    #[serde(default)]
    pub inset: bool,
}

impl BoxShadowDesc {
    pub fn to_gpui(&self) -> Option<gpui::BoxShadow> {
        Some(gpui::BoxShadow {
            color: gpui::rgba(self.color.hex()?).into(),
            offset: gpui::point(gpui::px(self.offset_x as f32), gpui::px(self.offset_y as f32)),
            blur_radius: gpui::px(self.blur.max(0.0) as f32),
            spread_radius: gpui::px(self.spread as f32),
            inset: self.inset,
        })
    }
}

/// `boxShadow` value: accepts a single shadow object, an array of shadow
/// objects, or a CSS `box-shadow` string (including `"none"`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoxShadowValue(Vec<BoxShadowDesc>);

impl BoxShadowValue {
    pub fn shadows(&self) -> &[BoxShadowDesc] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for BoxShadowValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawBoxShadow {
            Str(String),
            One(BoxShadowDesc),
            Many(Vec<BoxShadowDesc>),
        }

        match RawBoxShadow::deserialize(deserializer)? {
            RawBoxShadow::Str(s) => match parse_box_shadow_css(&s) {
                Some(list) => Ok(Self(list)),
                None => {
                    log::warn!("Unparseable boxShadow value: {:?}", s);
                    Ok(Self(Vec::new()))
                }
            },
            RawBoxShadow::One(one) => Ok(Self(vec![one])),
            RawBoxShadow::Many(many) => Ok(Self(many)),
        }
    }
}

/// A dimension value that can be a number (pixels) or a string (percentage, auto, etc.)
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum DimensionValue {
    Pixels(f64),
    Percentage(f64), // 0.0 to 1.0
    Auto,
}

impl Default for DimensionValue {
    fn default() -> Self {
        DimensionValue::Auto
    }
}

impl<'de> Deserialize<'de> for DimensionValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::{self, Visitor};

        struct DimensionVisitor;

        impl<'de> Visitor<'de> for DimensionVisitor {
            type Value = DimensionValue;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a number or a string like '100%' or 'auto'")
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DimensionValue::Pixels(v))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DimensionValue::Pixels(v as f64))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(DimensionValue::Pixels(v as f64))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if v == "auto" {
                    Ok(DimensionValue::Auto)
                } else if v.ends_with('%') {
                    let num_str = v.trim_end_matches('%');
                    match num_str.parse::<f64>() {
                        Ok(n) => Ok(DimensionValue::Percentage(n / 100.0)),
                        Err(_) => Err(de::Error::custom(format!("invalid percentage: {}", v))),
                    }
                } else {
                    // Try to parse as a number
                    match v.parse::<f64>() {
                        Ok(n) => Ok(DimensionValue::Pixels(n)),
                        Err(_) => Err(de::Error::custom(format!("invalid dimension: {}", v))),
                    }
                }
            }
        }

        deserializer.deserialize_any(DimensionVisitor)
    }
}

/// Style description that can be serialized from JS
/// Note: This is only used for JSON deserialization, not direct napi binding
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleDesc {
    // Display
    pub display: Option<String>,
    pub visibility: Option<String>,

    // Flexbox
    pub flex_direction: Option<String>,
    pub flex_wrap: Option<String>,
    pub flex_grow: Option<f64>,
    pub flex_shrink: Option<f64>,
    pub flex_basis: Option<f64>,
    pub align_items: Option<String>,
    pub align_self: Option<String>,
    pub align_content: Option<String>,
    pub justify_content: Option<String>,
    pub gap: Option<f64>,
    pub row_gap: Option<f64>,
    pub column_gap: Option<f64>,
    pub grid_template_columns: Option<f64>,
    pub grid_template_rows: Option<f64>,
    pub grid_column_min: Option<String>,
    pub grid_row_min: Option<String>,

    // Sizing - now supports both numbers and strings like "100%" or "auto"
    pub width: Option<DimensionValue>,
    pub height: Option<DimensionValue>,
    pub min_width: Option<DimensionValue>,
    pub min_height: Option<DimensionValue>,
    pub max_width: Option<DimensionValue>,
    pub max_height: Option<DimensionValue>,

    // Spacing (padding)
    pub padding: Option<f64>,
    pub padding_top: Option<f64>,
    pub padding_right: Option<f64>,
    pub padding_bottom: Option<f64>,
    pub padding_left: Option<f64>,

    // Spacing (margin)
    pub margin: Option<f64>,
    pub margin_top: Option<f64>,
    pub margin_right: Option<f64>,
    pub margin_bottom: Option<f64>,
    pub margin_left: Option<f64>,

    // Position
    pub position: Option<String>,
    pub top: Option<f64>,
    pub right: Option<f64>,
    pub bottom: Option<f64>,
    pub left: Option<f64>,

    // Background & Colors
    pub background: Option<BackgroundValue>,
    pub background_color: Option<Color>,
    pub color: Option<Color>,
    pub opacity: Option<f64>,
    pub box_shadow: Option<BoxShadowValue>,

    // Border
    pub border_width: Option<f64>,
    pub border_top_width: Option<f64>,
    pub border_right_width: Option<f64>,
    pub border_bottom_width: Option<f64>,
    pub border_left_width: Option<f64>,
    pub border_color: Option<Color>,
    pub border_style: Option<String>,
    pub border_radius: Option<f64>,
    pub border_top_left_radius: Option<f64>,
    pub border_top_right_radius: Option<f64>,
    pub border_bottom_left_radius: Option<f64>,
    pub border_bottom_right_radius: Option<f64>,

    // Text
    pub font_size: Option<f64>,
    pub font_family: Option<String>,
    pub font_weight: Option<FontWeightValue>,
    pub font_style: Option<String>,
    pub text_decoration: Option<String>,
    pub text_align: Option<String>,
    pub line_height: Option<f64>,
    pub white_space: Option<String>,
    pub text_overflow: Option<String>,
    pub line_clamp: Option<f64>,

    // Overflow
    pub overflow: Option<String>,
    pub overflow_x: Option<String>,
    pub overflow_y: Option<String>,
    pub overscroll_behavior: Option<String>,
    pub overscroll_behavior_x: Option<String>,
    pub overscroll_behavior_y: Option<String>,

    // Cursor
    pub cursor: Option<String>,
    /// `"auto"` blocks mouse hits behind this element. `"none"` never does.
    /// Unset: block when this element paints a fill or is absolutely positioned.
    pub pointer_events: Option<String>,

    // Text selection. "none" opts an element and its subtree out of the
    // selection registry, so buttons and toolbars never start a drag.
    // Inherited down the tree like the CSS property of the same name.
    pub user_select: Option<String>,
    /// Selection wash colour for this subtree. Defaults to the theme accent at
    /// 35% opacity, the same tone Comet uses.
    pub selection_color: Option<Color>,

    // Pseudo-selector styles — applied by GPUI natively (no JS round-trip).
    // Uses Box to avoid infinite-size struct (StyleDesc contains StyleDesc).
    pub hover: Option<Box<StyleDesc>>,
    pub active: Option<Box<StyleDesc>>,
    pub focus: Option<Box<StyleDesc>>,
    pub focus_visible: Option<Box<StyleDesc>>,
    /// Applied while files dragged in from outside the app hover over the
    /// element, e.g. from Finder. Pairs with the `fileDrop` event.
    pub file_drag_over: Option<Box<StyleDesc>>,
    /// Applied while an in-app drag (a `draggable` element) hovers over the
    /// element. Pairs with the `drop` event.
    pub drag_over: Option<Box<StyleDesc>>,
}

/// Parse a color string (hex, rgb, etc.) to GPUI Hsla
pub fn parse_color(color: &str) -> Option<(f32, f32, f32, f32)> {
    let color = color.trim();

    // Handle hex colors
    if color.starts_with('#') {
        let hex = &color[1..];
        match hex.len() {
            3 => {
                // #RGB -> #RRGGBB
                let r = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()? as f32 / 255.0;
                return Some((r, g, b, 1.0));
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
                return Some((r, g, b, 1.0));
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()? as f32 / 255.0;
                return Some((r, g, b, a));
            }
            _ => return None,
        }
    }

    // Handle rgb/rgba
    if color.starts_with("rgb") {
        let inner = color
            .trim_start_matches("rgba(")
            .trim_start_matches("rgb(")
            .trim_end_matches(')');
        let parts: Vec<&str> = inner.split(',').map(|s| s.trim()).collect();

        if parts.len() >= 3 {
            let r = parts[0].parse::<f32>().ok()? / 255.0;
            let g = parts[1].parse::<f32>().ok()? / 255.0;
            let b = parts[2].parse::<f32>().ok()? / 255.0;
            let a = if parts.len() == 4 {
                parts[3].parse::<f32>().ok()?
            } else {
                1.0
            };
            return Some((r, g, b, a));
        }
    }

    None
}

/// Convert RGBA floats (0.0-1.0) to a hex u32 for GPUI's rgba() function
/// Format: 0xRRGGBBAA
pub fn rgba_to_hex(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let r = (r.clamp(0.0, 1.0) * 255.0) as u32;
    let g = (g.clamp(0.0, 1.0) * 255.0) as u32;
    let b = (b.clamp(0.0, 1.0) * 255.0) as u32;
    let a = (a.clamp(0.0, 1.0) * 255.0) as u32;
    (r << 24) | (g << 16) | (b << 8) | a
}

/// Parse a color string and return a hex u32 for GPUI
pub fn parse_color_hex(color: &str) -> Option<u32> {
    let (r, g, b, a) = parse_color(color)?;
    Some(rgba_to_hex(r, g, b, a))
}

/// Split `input` on top-level commas (ignoring commas inside parentheses).
fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (idx, ch) in input.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(input[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(input[start..].trim());
    parts
}

/// Split `input` on whitespace outside parentheses (so `rgba(0, 0, 0, 0.5)` stays intact).
fn split_top_level_whitespace(input: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (idx, ch) in input.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    tokens.push(&input[s..idx]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        tokens.push(&input[s..]);
    }
    tokens
}

fn parse_gradient_angle(token: &str) -> Option<f32> {
    let lower = token.trim().to_ascii_lowercase();
    if let Some(deg) = lower.strip_suffix("deg") {
        return deg.trim().parse::<f32>().ok().map(|v| v.rem_euclid(360.0));
    }
    if let Some(turn) = lower.strip_suffix("turn") {
        return turn
            .trim()
            .parse::<f32>()
            .ok()
            .map(|v| (v * 360.0).rem_euclid(360.0));
    }
    if let Some(rad) = lower.strip_suffix("rad") {
        return rad
            .trim()
            .parse::<f32>()
            .ok()
            .map(|v| v.to_degrees().rem_euclid(360.0));
    }
    let words: Vec<&str> = lower.split_whitespace().collect();
    match words.as_slice() {
        ["to", "top"] => Some(0.0),
        ["to", "right"] => Some(90.0),
        ["to", "bottom"] => Some(180.0),
        ["to", "left"] => Some(270.0),
        ["to", "top", "right"] | ["to", "right", "top"] => Some(45.0),
        ["to", "bottom", "right"] | ["to", "right", "bottom"] => Some(135.0),
        ["to", "bottom", "left"] | ["to", "left", "bottom"] => Some(225.0),
        ["to", "top", "left"] | ["to", "left", "top"] => Some(315.0),
        _ => None,
    }
}

fn parse_gradient_stop(raw: &str, default_pct: f32) -> Option<GradientStop> {
    let tokens = split_top_level_whitespace(raw);
    match tokens.as_slice() {
        [color] => Some(GradientStop {
            rgba: parse_color_hex(color)?,
            percentage: default_pct,
        }),
        [color, pct] => {
            let pct_num = pct.strip_suffix('%')?.parse::<f32>().ok()?;
            Some(GradientStop {
                rgba: parse_color_hex(color)?,
                percentage: (pct_num / 100.0).clamp(0.0, 1.0),
            })
        }
        _ => None,
    }
}

/// Parse a CSS `linear-gradient(<angle>, <stop>, <stop>)` (angle optional,
/// defaulting to `180deg` / `to bottom`).
pub fn parse_linear_gradient(input: &str) -> Option<LinearGradient> {
    let trimmed = input.trim();
    let lower_prefix = trimmed.get(..16)?;
    if !lower_prefix.eq_ignore_ascii_case("linear-gradient(") || !trimmed.ends_with(')') {
        return None;
    }
    let inner = &trimmed[16..trimmed.len() - 1];
    let parts = split_top_level_commas(inner);
    match parts.as_slice() {
        [from, to] => Some(LinearGradient {
            angle: 180.0,
            from: parse_gradient_stop(from, 0.0)?,
            to: parse_gradient_stop(to, 1.0)?,
        }),
        [angle, from, to] => Some(LinearGradient {
            angle: parse_gradient_angle(angle)?,
            from: parse_gradient_stop(from, 0.0)?,
            to: parse_gradient_stop(to, 1.0)?,
        }),
        _ => None,
    }
}

fn parse_css_px(token: &str) -> Option<f64> {
    let stripped = token
        .strip_suffix("px")
        .or_else(|| token.strip_suffix("PX"))
        .unwrap_or(token);
    stripped.parse::<f64>().ok()
}

/// Parse a CSS `box-shadow` string (one or more comma-separated shadows, or `"none"`).
pub fn parse_box_shadow_css(input: &str) -> Option<Vec<BoxShadowDesc>> {
    let trimmed = input.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut shadows = Vec::new();
    for part in split_top_level_commas(trimmed) {
        if part.is_empty() {
            return None;
        }
        let tokens = split_top_level_whitespace(part);
        let mut lengths = Vec::new();
        let mut color: Option<Color> = None;
        let mut inset = false;
        for token in tokens {
            if token.eq_ignore_ascii_case("inset") {
                if inset {
                    return None;
                }
                inset = true;
            } else if let Some(px) = parse_css_px(token) {
                lengths.push(px);
            } else if color.is_none() && parse_color_hex(token).is_some() {
                color = Some(Color::from(token.to_string()));
            } else {
                return None;
            }
        }
        if !(2..=4).contains(&lengths.len()) {
            return None;
        }
        let color = color?;
        shadows.push(BoxShadowDesc {
            color,
            offset_x: lengths[0],
            offset_y: lengths[1],
            blur: lengths.get(2).copied().unwrap_or(0.0),
            spread: lengths.get(3).copied().unwrap_or(0.0),
            inset,
        });
    }
    Some(shadows)
}

/// Whether this style should insert a mouse hitbox.
///
/// GPUI only hit-tests elements that own a hitbox. A painted overlay without
/// one stays visible while clicks fall through. CSS `pointer-events` maps
/// here: `none` never blocks, `auto` always does. Unset follows the painted
/// surface: a fill or an absolute/fixed box blocks.
///
/// In-flow fills use BlockMouseExceptScroll so a parent scroller still gets
/// the wheel. `occlude()` (BlockMouse) is only for overlays that steal it.
pub fn should_occlude(style: &StyleDesc) -> bool {
    match style.pointer_events.as_deref() {
        Some("none") => return false,
        Some("auto") => return true,
        _ => {}
    }
    if matches!(style.position.as_deref(), Some("absolute") | Some("fixed")) {
        return true;
    }
    style.has_opaque_background()
}

impl StyleDesc {
    /// Whether `backgroundColor` or `background` paints a visible fill.
    pub fn has_opaque_background(&self) -> bool {
        if let Some(color) = self.background_color.as_ref() {
            return match color.hex() {
                Some(hex) => hex & 0xFF > 0,
                None => true,
            };
        }
        self.background
            .as_ref()
            .is_some_and(BackgroundValue::has_opaque_fill)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_visual_style_keys_and_pseudo_styles() {
        let style: StyleDesc = serde_json::from_str(
            r##"{
                "boxShadow": [
                    { "offsetX": 2, "offsetY": 4, "blur": 8, "spread": 1, "color": "#00000080" },
                    { "offsetX": 0, "offsetY": 1, "blur": 2, "color": "rgba(255, 0, 0, 0.5)", "inset": true }
                ],
                "background": "linear-gradient(90deg, #ff0000 10%, rgba(0, 0, 255, 0.5) 90%)",
                "borderStyle": "dashed",
                "textDecoration": "underline",
                "fontStyle": "italic",
                "focus": { "borderColor": "#00ff00" },
                "focusVisible": { "borderWidth": 2 }
            }"##,
        )
        .expect("StyleDesc should deserialize new visual style keys");

        assert_eq!(style.border_style.as_deref(), Some("dashed"));
        assert_eq!(style.text_decoration.as_deref(), Some("underline"));
        assert_eq!(style.font_style.as_deref(), Some("italic"));
        assert!(style.focus.is_some());
        assert!(style.focus_visible.is_some());

        let shadows = style.box_shadow.as_ref().expect("boxShadow parsed").shadows();
        assert_eq!(shadows.len(), 2);
        assert_eq!(shadows[0].offset_x, 2.0);
        assert_eq!(shadows[0].offset_y, 4.0);
        assert_eq!(shadows[0].blur, 8.0);
        assert_eq!(shadows[0].spread, 1.0);
        assert!(!shadows[0].inset);
        assert!(shadows[1].inset);

        let bg = style.background.as_ref().expect("background parsed");
        assert!(bg.is_gradient());
        assert!(should_occlude(&style));
    }

    #[test]
    fn parses_css_box_shadow_string_and_none() {
        let single: StyleDesc = serde_json::from_str(
            r##"{ "boxShadow": "0 4px 12px 2px rgba(0, 0, 0, 0.5)" }"##,
        )
        .unwrap();
        let shadows = single.box_shadow.as_ref().unwrap().shadows();
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].offset_x, 0.0);
        assert_eq!(shadows[0].offset_y, 4.0);
        assert_eq!(shadows[0].blur, 12.0);
        assert_eq!(shadows[0].spread, 2.0);

        let cleared: StyleDesc = serde_json::from_str(r#"{ "boxShadow": "none" }"#).unwrap();
        assert!(cleared.box_shadow.as_ref().unwrap().shadows().is_empty());
    }

    #[test]
    fn invalid_background_does_not_occlude_and_gradient_directions_parse() {
        let bad: StyleDesc =
            serde_json::from_str(r#"{ "background": "not-a-valid-background" }"#).unwrap();
        assert!(!should_occlude(&bad));

        let dir: StyleDesc =
            serde_json::from_str(r##"{ "background": "linear-gradient(to right, #ff0000, #0000ff)" }"##)
                .unwrap();
        assert!(dir.background.as_ref().unwrap().is_gradient());
    }

    #[test]
    fn apply_styles_maps_new_keys_to_gpui_style_refinement() {
        let style: StyleDesc = serde_json::from_str(
            r##"{
                "boxShadow": { "offsetX": 1, "offsetY": 2, "blur": 6, "spread": 0, "color": "#000000ff" },
                "background": "linear-gradient(180deg, #ff0000, #0000ff)",
                "borderStyle": "dashed",
                "textDecoration": "line-through",
                "fontStyle": "italic"
            }"##,
        )
        .unwrap();

        let refined = crate::renderer::apply_styles(gpui::StyleRefinement::default(), &style);
        assert_eq!(refined.box_shadow.as_ref().map(|v| v.len()), Some(1));
        assert!(refined.background.is_some());
        assert_eq!(refined.border_style, Some(gpui::BorderStyle::Dashed));
        assert!(refined.text.strikethrough.is_some());
        assert_eq!(refined.text.font_style, Some(gpui::FontStyle::Italic));

        // Setting back to defaults clears them.
        let reset: StyleDesc = serde_json::from_str(
            r#"{
                "boxShadow": "none",
                "borderStyle": "solid",
                "textDecoration": "none",
                "fontStyle": "normal"
            }"#,
        )
        .unwrap();
        let refined = crate::renderer::apply_styles(gpui::StyleRefinement::default(), &reset);
        assert_eq!(refined.box_shadow.as_ref().map(|v| v.len()), Some(0));
        assert_eq!(refined.border_style, Some(gpui::BorderStyle::Solid));
        assert!(refined.text.underline.is_none());
        assert!(refined.text.strikethrough.is_none());
        assert_eq!(refined.text.font_style, Some(gpui::FontStyle::Normal));
    }
}
