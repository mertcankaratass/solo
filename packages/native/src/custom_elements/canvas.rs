/// `<canvas>`: a retained drawing element.
///
/// The app passes a list of draw commands as the `commands` prop and the
/// element paints them with GPUI's `canvas()` and `window.paint_*` calls. A
/// redraw is a new `commands` value, so drawing goes through the normal
/// batched mutation path (one `setCustomProp`), with no immediate-mode calls
/// across FFI.
///
/// Commands are objects tagged by `op`, painted in order, in element-local
/// logical pixels, and clipped to the element's bounds:
///
/// ```text
/// { op: "rect",   x, y, width, height, radius?, fill?, stroke?, lineWidth? }
/// { op: "circle", cx, cy, r, fill?, stroke?, lineWidth? }
/// { op: "line",   x1, y1, x2, y2, stroke, lineWidth?, dash? }
/// { op: "path",   d, fill?, stroke?, lineWidth?, dash? }
/// { op: "text",   x, y, text, color?, fontSize?, fontWeight?, fontFamily?,
///                 align?: "start"|"center"|"end", baseline?: "top"|"middle"|"bottom" }
/// ```
///
/// `d` is an SVG path string (`M L H V Q C A Z`, absolute and relative).
/// A command that does not parse is skipped with a warning; the rest still
/// paint. Text is painted as chrome text: `getPaintedText` sees it, a text
/// selection does not.
use std::sync::Arc;

use gpui::{
    point, px, size, App, BorderStyle, Bounds, ContentMask, Corners, Edges, Font, Hsla,
    PathBuilder, Pixels, Point, SharedString, TextAlign, TextRun, Window,
};
use serde::Deserialize;

use super::{CustomElement, CustomElementFactory, CustomRenderContext};
use crate::style::{Color, FontWeightValue};

pub struct CanvasFactory;

impl CustomElementFactory for CanvasFactory {
    fn element_type(&self) -> &str {
        "canvas"
    }

    fn create(&self, _id: u64) -> Box<dyn CustomElement> {
        Box::new(CanvasElement::default())
    }
}

#[derive(Default)]
pub struct CanvasElement {
    commands: Arc<[Command]>,
}

// ── Commands ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Command {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default)]
        radius: f32,
        fill: Option<Color>,
        stroke: Option<Color>,
        line_width: Option<f32>,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        fill: Option<Color>,
        stroke: Option<Color>,
        line_width: Option<f32>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        stroke: Color,
        line_width: Option<f32>,
        dash: Option<Vec<f32>>,
    },
    Path {
        #[serde(rename = "d", deserialize_with = "deserialize_path")]
        segments: Vec<Segment>,
        fill: Option<Color>,
        stroke: Option<Color>,
        line_width: Option<f32>,
        dash: Option<Vec<f32>>,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        color: Option<Color>,
        font_size: Option<f32>,
        font_weight: Option<FontWeightValue>,
        font_family: Option<String>,
        #[serde(default)]
        align: TextAnchor,
        #[serde(default)]
        baseline: TextBaseline,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum TextAnchor {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum TextBaseline {
    #[default]
    Top,
    Middle,
    Bottom,
}

impl Command {
    /// Every colour must parse; a command with a bad colour is skipped rather
    /// than painted in a colour the app did not ask for.
    fn validate(&self) -> Result<(), String> {
        let colors: [Option<&Color>; 2] = match self {
            Command::Rect { fill, stroke, .. }
            | Command::Circle { fill, stroke, .. }
            | Command::Path { fill, stroke, .. } => [fill.as_ref(), stroke.as_ref()],
            Command::Line { stroke, .. } => [Some(stroke), None],
            Command::Text { color, .. } => [color.as_ref(), None],
        };
        for color in colors.into_iter().flatten() {
            if color.hex().is_none() {
                return Err(format!("invalid colour {:?}", &**color));
            }
        }
        Ok(())
    }
}

/// Parse the `commands` prop, keeping every command that parses.
fn parse_commands(value: serde_json::Value) -> Vec<Command> {
    let serde_json::Value::Array(items) = value else {
        if !value.is_null() {
            log::warn!("canvas: `commands` must be an array");
        }
        return Vec::new();
    };
    items
        .into_iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let parsed = serde_json::from_value::<Command>(item)
                .map_err(|e| e.to_string())
                .and_then(|command| command.validate().map(|()| command));
            match parsed {
                Ok(command) => Some(command),
                Err(e) => {
                    log::warn!("canvas: skipping command {index}: {e}");
                    None
                }
            }
        })
        .collect()
}

// ── SVG path data ────────────────────────────────────────────────────

/// One path segment in absolute element-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Segment {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo { cx: f32, cy: f32, x: f32, y: f32 },
    CubicTo { c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32 },
    ArcTo { rx: f32, ry: f32, rotation: f32, large_arc: bool, sweep: bool, x: f32, y: f32 },
    Close,
}

fn deserialize_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Segment>, D::Error> {
    let source = String::deserialize(d)?;
    parse_path(&source).map_err(serde::de::Error::custom)
}

/// Parse SVG path data into absolute segments.
fn parse_path(source: &str) -> Result<Vec<Segment>, String> {
    let mut tokens = PathTokens { s: source.as_bytes(), i: 0 };
    let mut out = Vec::new();
    let (mut x, mut y) = (0.0f32, 0.0f32);
    let (mut start_x, mut start_y) = (0.0f32, 0.0f32);
    let mut command: Option<u8> = None;

    loop {
        tokens.skip_separators();
        if tokens.at_end() {
            break;
        }
        if let Some(letter) = tokens.command() {
            command = Some(letter);
        } else if command.is_none() {
            return Err(format!("path data must start with a command at {}", tokens.i));
        }
        let letter = command.unwrap();
        let relative = letter.is_ascii_lowercase();
        let (dx, dy) = if relative { (x, y) } else { (0.0, 0.0) };
        match letter.to_ascii_uppercase() {
            b'M' => {
                x = tokens.number()? + dx;
                y = tokens.number()? + dy;
                out.push(Segment::MoveTo(x, y));
                (start_x, start_y) = (x, y);
                // Further coordinate pairs after a moveto are linetos.
                command = Some(if relative { b'l' } else { b'L' });
            }
            b'L' => {
                x = tokens.number()? + dx;
                y = tokens.number()? + dy;
                out.push(Segment::LineTo(x, y));
            }
            b'H' => {
                x = tokens.number()? + dx;
                out.push(Segment::LineTo(x, y));
            }
            b'V' => {
                y = tokens.number()? + dy;
                out.push(Segment::LineTo(x, y));
            }
            b'Q' => {
                let cx = tokens.number()? + dx;
                let cy = tokens.number()? + dy;
                x = tokens.number()? + dx;
                y = tokens.number()? + dy;
                out.push(Segment::QuadTo { cx, cy, x, y });
            }
            b'C' => {
                let c1x = tokens.number()? + dx;
                let c1y = tokens.number()? + dy;
                let c2x = tokens.number()? + dx;
                let c2y = tokens.number()? + dy;
                x = tokens.number()? + dx;
                y = tokens.number()? + dy;
                out.push(Segment::CubicTo { c1x, c1y, c2x, c2y, x, y });
            }
            b'A' => {
                let rx = tokens.number()?;
                let ry = tokens.number()?;
                let rotation = tokens.number()?;
                let large_arc = tokens.flag()?;
                let sweep = tokens.flag()?;
                x = tokens.number()? + dx;
                y = tokens.number()? + dy;
                out.push(Segment::ArcTo { rx, ry, rotation, large_arc, sweep, x, y });
            }
            b'Z' => {
                out.push(Segment::Close);
                (x, y) = (start_x, start_y);
                command = None;
            }
            other => return Err(format!("unsupported path command {:?}", other as char)),
        }
    }
    if !matches!(out.first(), None | Some(Segment::MoveTo(..))) {
        return Err("path data must start with M".into());
    }
    Ok(out)
}

struct PathTokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl PathTokens<'_> {
    fn at_end(&self) -> bool {
        self.i >= self.s.len()
    }

    fn skip_separators(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }

    fn number(&mut self) -> Result<f32, String> {
        self.skip_separators();
        let start = self.i;
        let s = self.s;
        let mut i = self.i;
        if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
            i += 1;
        }
        let mut seen_dot = false;
        while i < s.len() && (s[i].is_ascii_digit() || (s[i] == b'.' && !seen_dot)) {
            seen_dot |= s[i] == b'.';
            i += 1;
        }
        if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
            let mut j = i + 1;
            if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
                j += 1;
            }
            if j < s.len() && s[j].is_ascii_digit() {
                i = j;
                while i < s.len() && s[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        let text = std::str::from_utf8(&s[start..i]).unwrap_or("");
        let value: f32 = text
            .parse()
            .map_err(|_| format!("expected a number at {start}"))?;
        if !value.is_finite() {
            return Err(format!("number out of range at {start}"));
        }
        self.i = i;
        Ok(value)
    }

    fn flag(&mut self) -> Result<bool, String> {
        self.skip_separators();
        match self.s.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.i += 1;
                Ok(true)
            }
            _ => Err(format!("expected an arc flag (0 or 1) at {}", self.i)),
        }
    }
}

// ── Painting ─────────────────────────────────────────────────────────

/// Text defaults taken from the element's own style when it has one.
struct TextDefaults {
    color: Option<Hsla>,
    font_size: Option<f32>,
    font_family: Option<SharedString>,
    font_weight: Option<gpui::FontWeight>,
}

fn hsla(color: &Color) -> Option<Hsla> {
    color.hex().map(|hex| gpui::rgba(hex).into())
}

fn paint_commands(
    commands: &[Command],
    defaults: &TextDefaults,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let origin = bounds.origin;
    let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));

    for command in commands {
        match command {
            Command::Rect { x, y, width, height, radius, fill, stroke, line_width } => {
                let rect = Bounds::new(at(*x, *y), size(px(width.max(0.0)), px(height.max(0.0))));
                paint_box(rect, *radius, fill, stroke, *line_width, window);
            }
            Command::Circle { cx: center_x, cy: center_y, r, fill, stroke, line_width } => {
                let r = r.max(0.0);
                let rect = Bounds::new(at(center_x - r, center_y - r), size(px(2.0 * r), px(2.0 * r)));
                paint_box(rect, r, fill, stroke, *line_width, window);
            }
            Command::Line { x1, y1, x2, y2, stroke, line_width, dash } => {
                let mut builder = stroke_builder(*line_width, dash.as_deref());
                builder.move_to(at(*x1, *y1));
                builder.line_to(at(*x2, *y2));
                paint_built(builder, stroke, window);
            }
            Command::Path { segments, fill, stroke, line_width, dash } => {
                if let Some(fill) = fill {
                    let mut builder = PathBuilder::fill();
                    replay(&mut builder, segments, origin);
                    paint_built(builder, fill, window);
                }
                if let Some(stroke) = stroke {
                    let mut builder = stroke_builder(*line_width, dash.as_deref());
                    replay(&mut builder, segments, origin);
                    paint_built(builder, stroke, window);
                }
            }
            Command::Text {
                x,
                y,
                text,
                color,
                font_size,
                font_weight,
                font_family,
                align,
                baseline,
            } => {
                let style = window.text_style();
                let font_size = px(font_size
                    .or(defaults.font_size)
                    .unwrap_or_else(|| f32::from(style.font_size.to_pixels(window.rem_size()))));
                let color = color
                    .as_ref()
                    .and_then(hsla)
                    .or(defaults.color)
                    .unwrap_or(style.color);
                let base = style.font();
                let font = Font {
                    family: font_family
                        .clone()
                        .map(SharedString::from)
                        .or_else(|| defaults.font_family.clone())
                        .unwrap_or(base.family.clone()),
                    weight: font_weight
                        .as_ref()
                        .map(crate::renderer::parse_font_weight)
                        .or(defaults.font_weight)
                        .unwrap_or(base.weight),
                    ..base
                };
                let shown: SharedString = text
                    .chars()
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect::<String>()
                    .into();
                let run = TextRun {
                    len: shown.len(),
                    font,
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(shown.clone(), font_size, &[run], None);
                let line_height = font_size * 1.25;
                let left = match align {
                    TextAnchor::Start => px(*x),
                    TextAnchor::Center => px(*x) - line.width / 2.0,
                    TextAnchor::End => px(*x) - line.width,
                };
                let top = match baseline {
                    TextBaseline::Top => px(*y),
                    TextBaseline::Middle => px(*y) - line_height / 2.0,
                    TextBaseline::Bottom => px(*y) - line_height,
                };
                let _ = line.paint(
                    point(origin.x + left, origin.y + top),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                crate::text::log_painted_text(window, shown);
            }
        }
    }
}

/// Rectangles and circles are quads, so their edges are anti-aliased the same
/// way as a `<View>`'s. The stroke is drawn inside the shape, like a border.
fn paint_box(
    rect: Bounds<Pixels>,
    radius: f32,
    fill: &Option<Color>,
    stroke: &Option<Color>,
    line_width: Option<f32>,
    window: &mut Window,
) {
    let fill = fill.as_ref().and_then(hsla);
    let stroke = stroke.as_ref().and_then(hsla);
    if fill.is_none() && stroke.is_none() {
        return;
    }
    let border = if stroke.is_some() { line_width.unwrap_or(1.0).max(0.0) } else { 0.0 };
    window.paint_quad(gpui::quad(
        rect,
        Corners::all(px(radius.max(0.0))),
        fill.unwrap_or_default(),
        Edges::all(px(border)),
        stroke.unwrap_or_default(),
        BorderStyle::Solid,
    ));
}

fn stroke_builder(line_width: Option<f32>, dash: Option<&[f32]>) -> PathBuilder {
    let builder = PathBuilder::stroke(px(line_width.unwrap_or(1.0).max(0.0)));
    match dash {
        Some(dash) if !dash.is_empty() => {
            builder.dash_array(&dash.iter().map(|d| px(*d)).collect::<Vec<_>>())
        }
        _ => builder,
    }
}

fn replay(builder: &mut PathBuilder, segments: &[Segment], origin: Point<Pixels>) {
    let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    for segment in segments {
        match *segment {
            Segment::MoveTo(x, y) => builder.move_to(at(x, y)),
            Segment::LineTo(x, y) => builder.line_to(at(x, y)),
            Segment::QuadTo { cx, cy, x, y } => builder.curve_to(at(x, y), at(cx, cy)),
            Segment::CubicTo { c1x, c1y, c2x, c2y, x, y } => {
                builder.cubic_bezier_to(at(x, y), at(c1x, c1y), at(c2x, c2y))
            }
            Segment::ArcTo { rx, ry, rotation, large_arc, sweep, x, y } => {
                builder.arc_to(point(px(rx), px(ry)), px(rotation), large_arc, sweep, at(x, y))
            }
            Segment::Close => builder.close(),
        }
    }
}

fn paint_built(builder: PathBuilder, color: &Color, window: &mut Window) {
    let Some(color) = hsla(color) else { return };
    match builder.build() {
        Ok(path) => window.paint_path(path, color),
        Err(e) => log::warn!("canvas: could not build path: {e:?}"),
    }
}

impl CustomElement for CanvasElement {
    fn render(
        &mut self,
        ctx: CustomRenderContext,
        _window: &mut gpui::Window,
        _cx: &mut gpui::Context<crate::renderer::SoloView>,
    ) -> gpui::AnyElement {
        use gpui::prelude::*;

        let commands = self.commands.clone();
        let defaults = TextDefaults {
            color: ctx.style.and_then(|s| s.color.as_ref()).and_then(hsla),
            font_size: ctx.style.and_then(|s| s.font_size).map(|n| n as f32),
            font_family: ctx
                .style
                .and_then(|s| s.font_family.clone())
                .map(SharedString::from),
            font_weight: ctx
                .style
                .and_then(|s| s.font_weight.as_ref())
                .map(crate::renderer::parse_font_weight),
        };
        let mut el = gpui::canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    paint_commands(&commands, &defaults, bounds, window, cx);
                });
            },
        );
        if let Some(style) = ctx.style {
            el = crate::renderer::apply_styles(el, style);
        }

        let any = el.into_any_element();
        if cfg!(feature = "automation") || ctx.events.contains("layout") {
            crate::automation::with_bounds_tracking(ctx.id, any)
        } else {
            any
        }
    }

    fn set_prop(&mut self, key: &str, value: serde_json::Value) {
        if key == "commands" {
            self.commands = parse_commands(value).into();
        }
    }

    fn supported_props(&self) -> &[&str] {
        &["commands"]
    }

    fn get_prop(&self, _key: &str) -> Option<serde_json::Value> {
        None
    }

    fn supported_events(&self) -> &[&str] {
        &[]
    }

    fn destroy(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_absolute_and_relative_path_data() {
        let segments = parse_path("M10 20 l5 0 h5 v-10 Z m1,1 L 2 3").unwrap();
        assert_eq!(
            segments,
            vec![
                Segment::MoveTo(10.0, 20.0),
                Segment::LineTo(15.0, 20.0),
                Segment::LineTo(20.0, 20.0),
                Segment::LineTo(20.0, 10.0),
                Segment::Close,
                // After Z the current point is the subpath start (10, 20).
                Segment::MoveTo(11.0, 21.0),
                Segment::LineTo(2.0, 3.0),
            ]
        );
    }

    #[test]
    fn parses_curves_arcs_and_implicit_linetos() {
        let segments = parse_path("M0 0 10 10 q5 -5 10 0 C1 2 3 4 5 6 a5 5 0 0 1 10 0").unwrap();
        assert_eq!(
            segments,
            vec![
                Segment::MoveTo(0.0, 0.0),
                Segment::LineTo(10.0, 10.0),
                Segment::QuadTo { cx: 15.0, cy: 5.0, x: 20.0, y: 10.0 },
                Segment::CubicTo { c1x: 1.0, c1y: 2.0, c2x: 3.0, c2y: 4.0, x: 5.0, y: 6.0 },
                Segment::ArcTo {
                    rx: 5.0,
                    ry: 5.0,
                    rotation: 0.0,
                    large_arc: false,
                    sweep: true,
                    x: 15.0,
                    y: 6.0
                },
            ]
        );
    }

    #[test]
    fn parses_compact_numbers() {
        let segments = parse_path("M-1.5-2.5L.5.5e1").unwrap();
        assert_eq!(segments, vec![Segment::MoveTo(-1.5, -2.5), Segment::LineTo(0.5, 5.0)]);
    }

    #[test]
    fn rejects_malformed_path_data() {
        assert!(parse_path("L 1 2").is_err());
        assert!(parse_path("M 1").is_err());
        assert!(parse_path("M 1 2 X 3").is_err());
        assert!(parse_path("M 0 0 A 5 5 0 2 1 3 3").is_err());
    }

    #[test]
    fn skips_invalid_commands_and_keeps_the_rest() {
        let commands = parse_commands(json!([
            { "op": "rect", "x": 0, "y": 0, "width": 10, "height": 10, "fill": "#ff0000" },
            { "op": "rect", "x": 0, "y": 0 },
            { "op": "circle", "cx": 5, "cy": 5, "r": 2, "fill": "not-a-colour" },
            { "op": "path", "d": "Q 1" },
            { "op": "blob" },
            { "op": "line", "x1": 0, "y1": 0, "x2": 1, "y2": 1, "stroke": "#000", "lineWidth": 2, "dash": [4, 2] },
            { "op": "text", "x": 1, "y": 2, "text": "hi", "align": "center", "baseline": "middle", "fontWeight": "bold" },
        ]));
        assert_eq!(commands.len(), 3);
        assert!(matches!(commands[0], Command::Rect { .. }));
        assert!(matches!(
            commands[1],
            Command::Line { line_width: Some(2.0), ref dash, .. } if dash.as_deref() == Some(&[4.0, 2.0][..])
        ));
        assert!(matches!(
            commands[2],
            Command::Text { align: TextAnchor::Center, baseline: TextBaseline::Middle, .. }
        ));
    }

    #[test]
    fn non_array_commands_paint_nothing() {
        assert!(parse_commands(serde_json::Value::Null).is_empty());
        assert!(parse_commands(json!({ "op": "rect" })).is_empty());
    }
}
