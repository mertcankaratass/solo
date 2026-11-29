//! Native motion tracks resolved during GPUI rendering, outside Solid.

use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::style::{Color, DimensionValue, StyleDesc};

/// A colour a motion animates, as `0xRRGGBBAA`. Parsed from any CSS colour
/// string Solo understands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MotionColor(u32);

impl<'de> Deserialize<'de> for MotionColor {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let source = String::deserialize(deserializer)?;
        crate::style::parse_color_hex(&source)
            .map(MotionColor)
            .ok_or_else(|| serde::de::Error::custom(format!("motion colour is not a colour: {source}")))
    }
}

impl MotionColor {
    /// Interpolate in OKLab with premultiplied alpha, so midpoints keep their
    /// lightness and a fade from transparent does not pass through grey.
    fn mix(self, target: Self, progress: f64) -> Self {
        if progress <= 0.0 {
            return self;
        }
        if progress >= 1.0 {
            return target;
        }
        let (from, from_alpha) = oklab(self.0);
        let (to, to_alpha) = oklab(target.0);
        let alpha = from_alpha + (to_alpha - from_alpha) * progress;
        if alpha <= 0.0 {
            return MotionColor(0);
        }
        let mut lab = [0.0; 3];
        for (i, channel) in lab.iter_mut().enumerate() {
            let premultiplied = from[i] * from_alpha + (to[i] * to_alpha - from[i] * from_alpha) * progress;
            *channel = premultiplied / alpha;
        }
        MotionColor(from_oklab(lab, alpha))
    }
}

fn oklab(rgba: u32) -> ([f64; 3], f64) {
    fn linear(channel: u32) -> f64 {
        let c = f64::from(channel & 0xff) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    let (r, g, b) = (linear(rgba >> 24), linear(rgba >> 16), linear(rgba >> 8));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let lab = [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ];
    (lab, f64::from(rgba & 0xff) / 255.0)
}

fn from_oklab([lightness, a, b]: [f64; 3], alpha: f64) -> u32 {
    fn encode(c: f64) -> f64 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }
    let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    let r = 4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s;
    let g = -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s;
    let byte = |c: f64| (c.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(encode(r)) << 24) | (byte(encode(g)) << 16) | (byte(encode(b)) << 8) | byte(alpha)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MotionStyle {
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub opacity: Option<f64>,
    pub top: Option<f64>,
    pub right: Option<f64>,
    pub bottom: Option<f64>,
    pub left: Option<f64>,
    pub border_radius: Option<f64>,
    pub background_color: Option<MotionColor>,
    pub border_color: Option<MotionColor>,
    pub color: Option<MotionColor>,
    /// Paint offsets: the element moves without moving its siblings.
    pub translate_x: Option<f64>,
    pub translate_y: Option<f64>,
}

impl MotionStyle {
    fn interpolate(self, target: Self, progress: f64) -> Self {
        fn value(from: Option<f64>, to: Option<f64>, progress: f64) -> Option<f64> {
            to.map(|to| from.unwrap_or(to) + (to - from.unwrap_or(to)) * progress)
        }
        fn colour(from: Option<MotionColor>, to: Option<MotionColor>, progress: f64) -> Option<MotionColor> {
            to.map(|to| from.unwrap_or(to).mix(to, progress))
        }

        Self {
            width: value(self.width, target.width, progress),
            height: value(self.height, target.height, progress),
            opacity: value(self.opacity, target.opacity, progress),
            top: value(self.top, target.top, progress),
            right: value(self.right, target.right, progress),
            bottom: value(self.bottom, target.bottom, progress),
            left: value(self.left, target.left, progress),
            border_radius: value(self.border_radius, target.border_radius, progress),
            background_color: colour(self.background_color, target.background_color, progress),
            border_color: colour(self.border_color, target.border_color, progress),
            color: colour(self.color, target.color, progress),
            translate_x: value(self.translate_x, target.translate_x, progress),
            translate_y: value(self.translate_y, target.translate_y, progress),
        }
    }

    /// The animatable values `style` already has, with opacity 1 and no
    /// translate where it sets none.
    fn from_base(style: Option<&StyleDesc>) -> Self {
        let pixels = |value: &Option<DimensionValue>| match value {
            Some(DimensionValue::Pixels(value)) => Some(*value),
            _ => None,
        };
        let colour = |value: &Option<Color>| value.as_ref().and_then(Color::hex).map(MotionColor);
        let Some(style) = style else {
            return Self {
                opacity: Some(1.0),
                translate_x: Some(0.0),
                translate_y: Some(0.0),
                ..Self::default()
            };
        };
        Self {
            width: pixels(&style.width),
            height: pixels(&style.height),
            opacity: Some(style.opacity.unwrap_or(1.0)),
            top: style.top,
            right: style.right,
            bottom: style.bottom,
            left: style.left,
            border_radius: style.border_radius,
            background_color: colour(&style.background_color),
            border_color: colour(&style.border_color),
            color: colour(&style.color),
            translate_x: Some(0.0),
            translate_y: Some(0.0),
        }
    }

    /// `self` with every property `over` sets replaced by its value.
    fn overlay(self, over: Self) -> Self {
        Self {
            width: over.width.or(self.width),
            height: over.height.or(self.height),
            opacity: over.opacity.or(self.opacity),
            top: over.top.or(self.top),
            right: over.right.or(self.right),
            bottom: over.bottom.or(self.bottom),
            left: over.left.or(self.left),
            border_radius: over.border_radius.or(self.border_radius),
            background_color: over.background_color.or(self.background_color),
            border_color: over.border_color.or(self.border_color),
            color: over.color.or(self.color),
            translate_x: over.translate_x.or(self.translate_x),
            translate_y: over.translate_y.or(self.translate_y),
        }
    }

    pub(crate) fn apply_to(self, style: &mut StyleDesc) {
        if let Some(value) = self.width {
            style.width = Some(DimensionValue::Pixels(value));
        }
        if let Some(value) = self.height {
            style.height = Some(DimensionValue::Pixels(value));
        }
        if let Some(value) = self.opacity {
            style.opacity = Some(value);
        }
        if let Some(value) = self.top {
            style.top = Some(value);
        }
        if let Some(value) = self.right {
            style.right = Some(value);
        }
        if let Some(value) = self.bottom {
            style.bottom = Some(value);
        }
        if let Some(value) = self.left {
            style.left = Some(value);
        }
        if let Some(value) = self.border_radius {
            style.border_radius = Some(value);
        }
        if let Some(MotionColor(rgba)) = self.background_color {
            style.background_color = Some(Color::from_rgba(rgba));
        }
        if let Some(MotionColor(rgba)) = self.border_color {
            style.border_color = Some(Color::from_rgba(rgba));
        }
        if let Some(MotionColor(rgba)) = self.color {
            style.color = Some(Color::from_rgba(rgba));
        }
        // A translate shifts the element's inset: a relative element (the
        // default) moves after layout without moving its siblings. An
        // element placed from its right or bottom edge moves that edge.
        if let Some(dx) = self.translate_x {
            match (style.left, style.right) {
                (None, Some(right)) => style.right = Some(right - dx),
                (left, _) => style.left = Some(left.unwrap_or(0.0) + dx),
            }
        }
        if let Some(dy) = self.translate_y {
            match (style.top, style.bottom) {
                (None, Some(bottom)) => style.bottom = Some(bottom - dy),
                (top, _) => style.top = Some(top.unwrap_or(0.0) + dy),
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
enum MotionInitial {
    Disabled(bool),
    Style(MotionStyle),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
enum MotionEase {
    Name(String),
    CubicBezier([f64; 4]),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct MotionTransition {
    #[serde(default = "default_duration")]
    duration: f64,
    #[serde(default)]
    delay: f64,
    #[serde(default = "default_ease")]
    ease: MotionEase,
}

impl Default for MotionTransition {
    fn default() -> Self {
        Self {
            duration: default_duration(),
            delay: 0.0,
            ease: default_ease(),
        }
    }
}

fn default_duration() -> f64 {
    0.3
}

fn default_ease() -> MotionEase {
    MotionEase::Name("easeOut".to_string())
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct MotionDescription {
    #[serde(default)]
    initial: Option<MotionInitial>,
    animate: MotionStyle,
    /// Where the element animates to after it is removed.
    #[serde(default)]
    exit: Option<MotionStyle>,
    #[serde(default)]
    transition: MotionTransition,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct MotionFrame {
    pub style: MotionStyle,
    pub active: bool,
}

pub(crate) struct MotionState {
    source: serde_json::Value,
    from: MotionStyle,
    target: MotionStyle,
    transition: MotionTransition,
    exit: Option<MotionStyle>,
    /// The element was removed and is animating to `exit`.
    exiting: bool,
    started: Instant,
    valid: bool,
    /// The resolved style of a settled animation, with the element revision
    /// it was resolved against.
    settled: Option<(u64, Rc<StyleDesc>)>,
}

impl MotionState {
    pub(crate) fn new(source: &serde_json::Value, now: Instant) -> Result<Self, String> {
        let description = parse_description(source)?;
        let from = match description.initial {
            Some(MotionInitial::Style(style)) => style,
            Some(MotionInitial::Disabled(false)) | None => description.animate,
            Some(MotionInitial::Disabled(true)) => unreachable!("validated above"),
        };

        Ok(Self {
            source: source.clone(),
            from,
            target: description.animate,
            transition: description.transition,
            exit: description.exit,
            exiting: false,
            started: now,
            valid: true,
            settled: None,
        })
    }

    pub(crate) fn invalid(source: &serde_json::Value, now: Instant) -> Self {
        Self {
            source: source.clone(),
            from: MotionStyle::default(),
            target: MotionStyle::default(),
            transition: MotionTransition::default(),
            exit: None,
            exiting: false,
            started: now,
            valid: false,
            settled: None,
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.valid
    }

    pub(crate) fn sync(&mut self, source: &serde_json::Value, now: Instant) -> Result<(), String> {
        if self.source == *source || self.exiting {
            return Ok(());
        }

        let description = match parse_description(source) {
            Ok(description) => description,
            Err(error) => {
                self.source = source.clone();
                self.valid = false;
                return Err(error);
            }
        };
        self.from = if self.valid {
            self.frame(now).style
        } else {
            match description.initial {
                Some(MotionInitial::Style(style)) => style,
                Some(MotionInitial::Disabled(false)) | None => description.animate,
                Some(MotionInitial::Disabled(true)) => unreachable!("validated above"),
            }
        };
        self.target = description.animate;
        self.transition = description.transition;
        self.exit = description.exit;
        self.started = now;
        self.source = source.clone();
        self.valid = true;
        Ok(())
    }

    /// Start animating from where the element is now to its `exit` state.
    /// False when the description has no `exit`, or is invalid.
    /// A property `exit` sets that the motion did not animate starts from the
    /// element's own style, `base`.
    pub(crate) fn begin_exit(&mut self, base: Option<&StyleDesc>, now: Instant) -> bool {
        if self.exiting {
            return true;
        }
        let Some(exit) = self.exit.filter(|_| self.valid) else {
            return false;
        };
        self.from = MotionStyle::from_base(base).overlay(self.frame(now).style);
        self.target = self.target.overlay(exit);
        self.started = now;
        self.settled = None;
        self.exiting = true;
        true
    }

    /// `base` (the element's style, at `revision`) with this frame applied,
    /// and whether the animation is still running. A settled animation reuses
    /// its last result until the element changes.
    pub(crate) fn resolve(
        &mut self,
        base: Option<&StyleDesc>,
        revision: u64,
        now: Instant,
    ) -> (Rc<StyleDesc>, bool) {
        let frame = self.frame(now);
        if !frame.active {
            if let Some((settled_revision, style)) = &self.settled {
                if *settled_revision == revision {
                    return (style.clone(), false);
                }
            }
        }
        let mut resolved = base.cloned().unwrap_or_default();
        frame.style.apply_to(&mut resolved);
        let resolved = Rc::new(resolved);
        self.settled = (!frame.active).then(|| (revision, resolved.clone()));
        (resolved, frame.active)
    }

    pub(crate) fn frame(&self, now: Instant) -> MotionFrame {
        let delay = seconds(self.transition.delay);
        let duration = seconds(self.transition.duration);
        let elapsed = now.saturating_duration_since(self.started);
        let raw = if elapsed <= delay {
            0.0
        } else if duration.is_zero() {
            1.0
        } else {
            elapsed.saturating_sub(delay).as_secs_f64() / duration.as_secs_f64()
        };
        let active = self.from != self.target && raw < 1.0;
        let progress = ease(raw.clamp(0.0, 1.0), &self.transition.ease);

        MotionFrame {
            style: self.from.interpolate(self.target, progress),
            active,
        }
    }
}

fn parse_description(source: &serde_json::Value) -> Result<MotionDescription, String> {
    let description: MotionDescription =
        serde_json::from_value(source.clone()).map_err(|error| error.to_string())?;

    if matches!(description.initial, Some(MotionInitial::Disabled(true))) {
        return Err("motion initial only accepts false or a style object".to_string());
    }
    validate_style(&description.animate)?;
    if let Some(MotionInitial::Style(initial)) = &description.initial {
        validate_style(initial)?;
    }
    if let Some(exit) = &description.exit {
        validate_style(exit)?;
    }
    validate_seconds(description.transition.duration, "duration")?;
    validate_seconds(description.transition.delay, "delay")?;
    validate_ease(&description.transition.ease)?;
    Ok(description)
}

fn validate_style(style: &MotionStyle) -> Result<(), String> {
    for (name, value) in [
        ("width", style.width),
        ("height", style.height),
        ("opacity", style.opacity),
        ("top", style.top),
        ("right", style.right),
        ("bottom", style.bottom),
        ("left", style.left),
        ("borderRadius", style.border_radius),
        ("translateX", style.translate_x),
        ("translateY", style.translate_y),
    ] {
        if value.is_some_and(|value| !value.is_finite() || value.abs() > f32::MAX as f64) {
            return Err(format!("motion {name} must fit a finite 32-bit float"));
        }
    }
    if style.width.is_some_and(|value| value < 0.0)
        || style.height.is_some_and(|value| value < 0.0)
        || style.border_radius.is_some_and(|value| value < 0.0)
    {
        return Err("motion sizes and borderRadius must be non-negative".to_string());
    }
    if style
        .opacity
        .is_some_and(|value| !(0.0..=1.0).contains(&value))
    {
        return Err("motion opacity must be between 0 and 1".to_string());
    }
    Ok(())
}

fn validate_seconds(value: f64, name: &str) -> Result<(), String> {
    if !value.is_finite() || value < 0.0 || Duration::try_from_secs_f64(value).is_err() {
        return Err(format!(
            "motion {name} must be a supported finite non-negative number"
        ));
    }
    Ok(())
}

fn validate_ease(ease: &MotionEase) -> Result<(), String> {
    match ease {
        MotionEase::Name(name)
            if matches!(
                name.as_str(),
                "linear" | "ease" | "easeIn" | "easeOut" | "easeInOut"
            ) => {}
        MotionEase::Name(name) => return Err(format!("unknown motion easing: {name}")),
        MotionEase::CubicBezier([x1, y1, x2, y2]) => {
            if ![x1, y1, x2, y2].iter().all(|value| value.is_finite())
                || !(0.0..=1.0).contains(x1)
                || !(0.0..=1.0).contains(x2)
            {
                return Err(
                    "motion cubic bezier values must be finite and x values must be 0..1"
                        .to_string(),
                );
            }
        }
    }
    Ok(())
}

fn seconds(value: f64) -> Duration {
    Duration::try_from_secs_f64(value).expect("motion durations are validated when parsed")
}

fn ease(progress: f64, ease: &MotionEase) -> f64 {
    let curve = match ease {
        MotionEase::CubicBezier(curve) => *curve,
        MotionEase::Name(name) => match name.as_str() {
            "linear" => return progress,
            "easeIn" => [0.42, 0.0, 1.0, 1.0],
            "easeInOut" => [0.42, 0.0, 0.58, 1.0],
            "ease" => [0.25, 0.1, 0.25, 1.0],
            _ => [0.0, 0.0, 0.58, 1.0],
        },
    };
    cubic_bezier(progress, curve)
}

fn cubic_bezier(x: f64, [x1, y1, x2, y2]: [f64; 4]) -> f64 {
    fn sample(t: f64, a: f64, b: f64) -> f64 {
        let c = 3.0 * a;
        let b = 3.0 * (b - a) - c;
        let a = 1.0 - c - b;
        ((a * t + b) * t + c) * t
    }

    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if sample(middle, x1, x2) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    sample((low + high) / 2.0, y1, y2).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_and_retargets_from_the_visible_value() {
        let started = Instant::now();
        let initial = serde_json::json!({
            "initial": { "width": 0.0 },
            "animate": { "width": 100.0 },
            "transition": { "duration": 1.0, "ease": "linear" }
        });
        let mut state = MotionState::new(&initial, started).unwrap();

        let middle = state.frame(started + Duration::from_millis(500));
        assert_eq!(middle.style.width, Some(50.0));
        assert!(middle.active);

        let reversed = serde_json::json!({
            "initial": false,
            "animate": { "width": 0.0 },
            "transition": { "duration": 1.0, "ease": "linear" }
        });
        let reversed_at = started + Duration::from_millis(500);
        state.sync(&reversed, reversed_at).unwrap();
        assert_eq!(state.frame(reversed_at).style.width, Some(50.0));
        assert_eq!(
            state
                .frame(reversed_at + Duration::from_millis(500))
                .style
                .width,
            Some(25.0)
        );
    }

    #[test]
    fn disabled_initial_state_starts_at_the_target() {
        let now = Instant::now();
        let description = serde_json::json!({
            "initial": false,
            "animate": { "width": 260.0 },
            "transition": { "duration": 0.2 }
        });
        let frame = MotionState::new(&description, now).unwrap().frame(now);

        assert_eq!(frame.style.width, Some(260.0));
        assert!(!frame.active);
    }

    #[test]
    fn rejects_unsafe_numbers_and_invalid_initial_booleans() {
        let now = Instant::now();
        for description in [
            serde_json::json!({ "animate": { "width": 1e300 }, "transition": {} }),
            serde_json::json!({ "animate": { "opacity": 2.0 }, "transition": {} }),
            serde_json::json!({ "animate": {}, "transition": { "duration": 1e300 } }),
            serde_json::json!({ "initial": true, "animate": {}, "transition": {} }),
        ] {
            assert!(MotionState::new(&description, now).is_err());
        }
    }

    #[test]
    fn finishes_at_the_exact_target() {
        let started = Instant::now();
        let description = serde_json::json!({
            "initial": { "width": 0.0 },
            "animate": { "width": 100.0 },
            "transition": { "duration": 0.2, "ease": "linear" }
        });
        let state = MotionState::new(&description, started).unwrap();
        let frame = state.frame(started + Duration::from_millis(200));

        assert_eq!(frame.style.width, Some(100.0));
        assert!(!frame.active);
    }

    #[test]
    fn colours_mix_in_oklab_and_end_exactly() {
        let black = MotionColor(0x000000ff);
        let white = MotionColor(0xffffffff);
        assert_eq!(black.mix(white, 0.0), black);
        assert_eq!(black.mix(white, 1.0), white);
        // OKLab lightness 0.5 is sRGB 99, not the 128 an sRGB mix gives.
        let middle = black.mix(white, 0.5).0;
        let grey = middle >> 24;
        assert!((98..=100).contains(&grey), "{middle:08x}");
        assert_eq!(middle >> 16 & 0xff, grey);
        assert_eq!(middle & 0xff, 0xff);
        // Premultiplied alpha: fading in from transparent black keeps the hue.
        let red = MotionColor(0xff0000ff);
        let half = MotionColor(0x00000000).mix(red, 0.5).0;
        assert_eq!(half >> 8, 0xff0000, "{half:08x}");
        assert!((127..=128).contains(&(half & 0xff)), "{half:08x}");
    }

    #[test]
    fn animates_colours_and_rejects_bad_ones() {
        let started = Instant::now();
        let description = serde_json::json!({
            "initial": { "backgroundColor": "#000000" },
            "animate": { "backgroundColor": "#ffffff" },
            "transition": { "duration": 1.0, "ease": "linear" }
        });
        let state = MotionState::new(&description, started).unwrap();
        let mut style = StyleDesc::default();
        state.frame(started + Duration::from_secs(1)).style.apply_to(&mut style);
        assert_eq!(style.background_color.as_ref().and_then(Color::hex), Some(0xffffffff));

        let bad = serde_json::json!({ "animate": { "color": "not a colour" } });
        assert!(MotionState::new(&bad, started).is_err());
    }

    #[test]
    fn translate_offsets_the_inset_it_is_placed_by() {
        let translate = MotionStyle {
            translate_x: Some(10.0),
            translate_y: Some(-4.0),
            ..MotionStyle::default()
        };
        let mut plain = StyleDesc::default();
        translate.apply_to(&mut plain);
        assert_eq!((plain.left, plain.top), (Some(10.0), Some(-4.0)));

        let mut from_bottom_right = StyleDesc {
            right: Some(20.0),
            bottom: Some(8.0),
            ..StyleDesc::default()
        };
        translate.apply_to(&mut from_bottom_right);
        assert_eq!(from_bottom_right.left, None);
        assert_eq!((from_bottom_right.right, from_bottom_right.bottom), (Some(10.0), Some(12.0)));
    }

    #[test]
    fn exit_animates_from_the_visible_style() {
        let started = Instant::now();
        let description = serde_json::json!({
            "initial": { "translateX": -40.0 },
            "animate": { "translateX": 0.0 },
            "exit": { "opacity": 0.0, "translateX": 40.0 },
            "transition": { "duration": 1.0, "ease": "linear" }
        });
        let mut state = MotionState::new(&description, started).unwrap();
        let removed = started + Duration::from_millis(500);
        let base = StyleDesc {
            opacity: Some(0.8),
            ..StyleDesc::default()
        };
        assert!(state.begin_exit(Some(&base), removed));

        let at_removal = state.frame(removed);
        assert_eq!(at_removal.style.translate_x, Some(-20.0));
        assert_eq!(at_removal.style.opacity, Some(0.8));
        assert!(at_removal.active);

        let middle = state.frame(removed + Duration::from_millis(500)).style;
        assert_eq!(middle.translate_x, Some(10.0));
        assert!((middle.opacity.unwrap() - 0.4).abs() < 1e-9);

        // An update to the description does not interrupt the exit.
        let update = serde_json::json!({ "animate": { "translateX": 100.0 } });
        state.sync(&update, removed).unwrap();
        let end = state.frame(removed + Duration::from_secs(1));
        assert_eq!((end.style.translate_x, end.style.opacity), (Some(40.0), Some(0.0)));
        assert!(!end.active);
    }

    #[test]
    fn begin_exit_is_false_without_an_exit() {
        let now = Instant::now();
        let description = serde_json::json!({ "animate": { "opacity": 1.0 } });
        let mut state = MotionState::new(&description, now).unwrap();
        assert!(!state.begin_exit(None, now));
    }
}
