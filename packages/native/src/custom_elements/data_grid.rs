/// `<data-grid>`: a grid for wide, tall query results.
///
/// The app pushes rows of formatted strings with `setRows`. The grid keeps
/// them here and, each frame, shapes and paints only the visible rows × the
/// visible columns, so scrolling runs no JavaScript and lays out nothing off
/// screen. The header row and the frozen leading columns are painted in place
/// over the scrolled body, in the body's frame, so they never lag it.
///
/// The scroll offset lives here in f64, and only the visible part reaches
/// GPUI, at coordinates relative to the grid. A million 24 px rows therefore
/// scroll exactly, where a 24,000,000 px layout would round to 2 px in f32.
///
/// Cell text is painted as chrome text (`crate::text::log_painted_text`):
/// `getPaintedText` sees it, but a text selection does not. The grid has its
/// own cell selection, copied as TSV with Cmd/Ctrl+C.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    div, fill, outline, point, px, size, App, Bounds, BorderStyle, ClipboardItem, ContentMask,
    CursorStyle, Element, ElementId, FocusHandle, Font, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, InteractiveElement, IntoElement, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, ScrollEvent, SharedString, Style, Styled, TextAlign, TextRun, Window,
};

use super::{CustomCallContext, CustomElement, CustomElementFactory, CustomRenderContext};
use crate::element_tree::CellRangePayload;
use crate::renderer::{emit_event_full, EventCallback};
use crate::theme::{with_alpha, Theme};

const DEFAULT_ROW_HEIGHT: f64 = 24.0;
const DEFAULT_COLUMN_WIDTH: f64 = 120.0;
const DEFAULT_OVERDRAW: usize = 20;
const DEFAULT_FONT_SIZE: f32 = 13.0;
const MIN_COLUMN_WIDTH: f64 = 24.0;
const CELL_PADDING: f64 = 8.0;
/// How far either side of a header edge a press starts a column resize.
const RESIZE_GRIP: f64 = 4.0;
const SCROLLBAR_WIDTH: f64 = 8.0;
const SCROLLBAR_INSET: f64 = 2.0;
const MIN_THUMB: f64 = 24.0;
/// Set in a cell's end offset when the cell is null.
const NULL_CELL: u32 = 1 << 31;

pub struct DataGridFactory;

impl CustomElementFactory for DataGridFactory {
    fn element_type(&self) -> &str {
        "data-grid"
    }

    fn create(&self, id: u64) -> Box<dyn CustomElement> {
        Box::new(DataGridElement::new(id))
    }
}

// ── Geometry ─────────────────────────────────────────────────────────

/// Column widths as running start offsets, and how many lead columns are
/// frozen. Grid coordinates put x = 0 at the grid's left edge: frozen columns
/// sit at their start offset, the rest move left by the horizontal scroll.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ColumnLayout {
    /// `starts[c]` is where column `c` starts; the last entry is the total.
    starts: Vec<f64>,
    frozen: usize,
}

impl ColumnLayout {
    pub(crate) fn new(widths: &[f64], frozen: usize) -> Self {
        let mut starts = Vec::with_capacity(widths.len() + 1);
        let mut x = 0.0;
        starts.push(x);
        for width in widths {
            x += width;
            starts.push(x);
        }
        Self {
            starts,
            frozen: frozen.min(widths.len()),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub(crate) fn frozen(&self) -> usize {
        self.frozen
    }

    pub(crate) fn width(&self, column: usize) -> f64 {
        self.starts[column + 1] - self.starts[column]
    }

    pub(crate) fn frozen_width(&self) -> f64 {
        self.starts[self.frozen]
    }

    /// The width of the columns that scroll.
    pub(crate) fn scrolling_width(&self) -> f64 {
        self.starts[self.len()] - self.frozen_width()
    }

    /// Where column `column` starts, in grid coordinates.
    pub(crate) fn left(&self, column: usize, scroll_x: f64) -> f64 {
        if column < self.frozen {
            self.starts[column]
        } else {
            self.starts[column] - scroll_x
        }
    }

    /// The scrolling columns that show in a grid `width` wide at `scroll_x`.
    pub(crate) fn visible(&self, scroll_x: f64, width: f64) -> Range<usize> {
        let view = width - self.frozen_width();
        if view <= 0.0 {
            return self.frozen..self.frozen;
        }
        // In content coordinates, the visible span is lo..hi.
        let lo = self.frozen_width() + scroll_x;
        let hi = lo + view;
        let len = self.len();
        let first = self.starts[1..].partition_point(|&end| end <= lo).max(self.frozen);
        let end = self.starts[..len].partition_point(|&start| start < hi);
        first..end.max(first)
    }

    /// The column under grid x `x`, frozen columns first.
    pub(crate) fn at(&self, x: f64, scroll_x: f64) -> Option<usize> {
        if x < 0.0 {
            return None;
        }
        let content = if x < self.frozen_width() { x } else { x + scroll_x };
        let column = self.starts[1..].partition_point(|&end| end <= content);
        (column < self.len()).then_some(column)
    }

    /// The column whose right edge is within `grip` of grid x `x`, for a
    /// resize. A scrolled column's edge under the frozen columns is hidden.
    pub(crate) fn edge_at(&self, x: f64, scroll_x: f64, grip: f64) -> Option<usize> {
        let frozen_width = self.frozen_width();
        let edge = |column: usize| self.left(column, scroll_x) + self.width(column);
        let near = |column: usize| (edge(column) - x).abs() <= grip;
        if let Some(column) = (0..self.frozen).rev().find(|&column| near(column)) {
            return Some(column);
        }
        let content = x + scroll_x;
        // The scrolling column whose end is nearest `content`.
        let after = self.starts[1..].partition_point(|&end| end < content);
        [after.checked_sub(1), Some(after)]
            .into_iter()
            .flatten()
            .filter(|&column| column >= self.frozen && column < self.len())
            .filter(|&column| edge(column) > frozen_width)
            .find(|&column| near(column))
    }

    /// The horizontal scroll that brings `column` into view, moving as little
    /// as possible. A frozen column is always in view.
    pub(crate) fn reveal(&self, column: usize, scroll_x: f64, width: f64) -> f64 {
        if column < self.frozen || column >= self.len() {
            return scroll_x;
        }
        let view = (width - self.frozen_width()).max(0.0);
        let start = self.starts[column] - self.frozen_width();
        let end = self.starts[column + 1] - self.frozen_width();
        if start < scroll_x || end - start > view {
            start
        } else if end > scroll_x + view {
            end - view
        } else {
            scroll_x
        }
    }
}

/// The rows that show in a body `height` tall at `scroll_y`.
pub(crate) fn visible_rows(scroll_y: f64, height: f64, row_height: f64, count: usize) -> Range<usize> {
    if height <= 0.0 || row_height <= 0.0 || count == 0 {
        return 0..0;
    }
    let first = ((scroll_y / row_height).floor().max(0.0) as usize).min(count);
    let end = (((scroll_y + height) / row_height).ceil().max(0.0) as usize).min(count);
    first..end.max(first)
}

/// The vertical scroll that brings `row` into view, moving as little as
/// possible.
pub(crate) fn reveal_row(row: usize, scroll_y: f64, height: f64, row_height: f64) -> f64 {
    let top = row as f64 * row_height;
    let bottom = top + row_height;
    if top < scroll_y || height < row_height {
        top
    } else if bottom > scroll_y + height {
        bottom - height
    } else {
        scroll_y
    }
}

/// The rows not loaded among `visible` widened by `overdraw` on each side:
/// from the first such row to one past the last.
pub(crate) fn needed_rows(
    visible: Range<usize>,
    overdraw: usize,
    count: usize,
    loaded: impl Fn(usize) -> bool,
) -> Option<Range<usize>> {
    if visible.is_empty() {
        return None;
    }
    let window = visible.start.saturating_sub(overdraw)..(visible.end + overdraw).min(count);
    let first = window.clone().find(|&row| !loaded(row))?;
    let last = window.rev().find(|&row| !loaded(row))?;
    Some(first..last + 1)
}

/// A scrollbar thumb, along its track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Thumb {
    pub start: f64,
    pub len: f64,
}

/// The thumb for content `content` long seen through `viewport` at `offset`,
/// on a track `track` long; none when everything fits.
pub(crate) fn thumb(track: f64, viewport: f64, content: f64, offset: f64) -> Option<Thumb> {
    if content <= viewport || track <= 0.0 {
        return None;
    }
    let len = (track * viewport / content).max(MIN_THUMB).min(track);
    let max_offset = content - viewport;
    let start = (track - len) * (offset / max_offset).clamp(0.0, 1.0);
    Some(Thumb { start, len })
}

/// The offset that puts a thumb `len` long at `start` on its track.
pub(crate) fn offset_for_thumb(track: f64, len: f64, viewport: f64, content: f64, start: f64) -> f64 {
    let room = track - len;
    if room <= 0.0 {
        return 0.0;
    }
    (start / room).clamp(0.0, 1.0) * (content - viewport).max(0.0)
}

// ── Data ─────────────────────────────────────────────────────────────

/// One pushed row: its cells' text back to back, and where each one ends.
struct Row {
    text: Box<str>,
    /// Byte end of each cell in `text`, with `NULL_CELL` set for a null one.
    ends: Box<[u32]>,
}

enum Cell<'a> {
    Text(&'a str),
    Null,
}

impl Row {
    fn from_json(cells: &serde_json::Value) -> Result<Self, String> {
        let cells = cells.as_array().ok_or("each row must be an array of cells")?;
        let mut text = String::new();
        let mut ends = Vec::with_capacity(cells.len());
        for cell in cells {
            match cell {
                serde_json::Value::String(value) => {
                    text.push_str(value);
                    ends.push(Self::end(&text)?);
                }
                serde_json::Value::Null => ends.push(Self::end(&text)? | NULL_CELL),
                _ => return Err("each cell must be a string or null".into()),
            }
        }
        Ok(Self {
            text: text.into_boxed_str(),
            ends: ends.into_boxed_slice(),
        })
    }

    fn end(text: &str) -> Result<u32, String> {
        u32::try_from(text.len())
            .ok()
            .filter(|&end| end < NULL_CELL)
            .ok_or_else(|| "a row's text must be under 2 GB".into())
    }

    /// Cell `column`, or `None` past the row's last cell.
    fn cell(&self, column: usize) -> Option<Cell<'_>> {
        let end = *self.ends.get(column)?;
        if end & NULL_CELL != 0 {
            return Some(Cell::Null);
        }
        let start = match column {
            0 => 0,
            _ => self.ends[column - 1] & !NULL_CELL,
        };
        Some(Cell::Text(&self.text[start as usize..end as usize]))
    }
}

/// A cell's position: its row and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CellPos {
    pub row: usize,
    pub column: usize,
}

/// A rectangle of cells from `anchor`, where it started, to `head`, which a
/// shift-move moves. Both are included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellRange {
    pub anchor: CellPos,
    pub head: CellPos,
}

impl CellRange {
    fn at(cell: CellPos) -> Self {
        Self {
            anchor: cell,
            head: cell,
        }
    }

    fn rows(&self) -> Range<usize> {
        self.anchor.row.min(self.head.row)..self.anchor.row.max(self.head.row) + 1
    }

    fn columns(&self) -> Range<usize> {
        self.anchor.column.min(self.head.column)..self.anchor.column.max(self.head.column) + 1
    }

    fn contains(&self, row: usize, column: usize) -> bool {
        self.rows().contains(&row) && self.columns().contains(&column)
    }
}

/// A cell as TSV, quoted as spreadsheets expect when it holds a tab, a line
/// break or a quote.
fn tsv_field(text: &str, out: &mut String) {
    if text.contains(['\t', '\n', '\r', '"']) {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, PartialEq)]
struct ColumnDef {
    key: String,
    title: SharedString,
    width: f64,
    align: Align,
}

impl ColumnDef {
    fn from_json(value: &serde_json::Value) -> Self {
        let text = |key: &str| value.get(key).and_then(|v| v.as_str()).unwrap_or_default();
        let key = text("key").to_string();
        let title = match value.get("title").and_then(|v| v.as_str()) {
            Some(title) => title.to_string(),
            None => key.clone(),
        };
        let width = value
            .get("width")
            .and_then(|v| v.as_f64())
            .filter(|width| width.is_finite())
            .unwrap_or(DEFAULT_COLUMN_WIDTH)
            .max(MIN_COLUMN_WIDTH);
        let align = match text("align") {
            "end" | "right" => Align::End,
            "center" => Align::Center,
            _ => Align::Start,
        };
        Self {
            key,
            title: title.into(),
            width,
            align,
        }
    }
}

// ── State ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    /// Extending the primary range from a press in the body or header.
    Select { header: bool },
    /// Resizing `column`, pressed at window x `from` when it was `width` wide.
    Resize { column: usize, from: f64, width: f64 },
    /// Dragging a scrollbar thumb grabbed `grab` pixels from its start.
    VerticalThumb { grab: f64 },
    HorizontalThumb { grab: f64 },
}

#[derive(Default)]
struct Emits {
    need_rows: bool,
    selection_change: bool,
    column_resize: bool,
    scroll_change: bool,
    cell_context_menu: bool,
    cell_double_click: bool,
}

struct GridState {
    id: u64,
    callback: Option<EventCallback>,
    emits: Emits,
    focus: Option<FocusHandle>,

    columns: Vec<ColumnDef>,
    /// Widths the user dragged, by column key. A width the app changes in
    /// `columns` replaces the dragged one.
    resized: HashMap<String, f64>,
    layout: ColumnLayout,
    row_count: usize,
    row_height: f64,
    frozen: usize,
    overdraw: usize,
    theme: Theme,
    font_family: Option<String>,
    font_size: Option<f32>,

    rows: Vec<Option<Row>>,
    /// Positive offsets into the body, clamped when the grid is laid out.
    scroll: (f64, f64),
    /// Where the grid was laid out last, in window coordinates.
    bounds: Option<Bounds<Pixels>>,
    selection: Vec<CellRange>,
    /// A cell to scroll into view once the grid has a size.
    reveal: Option<CellPos>,
    drag: Option<Drag>,

    reported_scroll: Option<[f64; 4]>,
    reported_need: Option<Range<usize>>,
    reported_selection: Vec<CellRange>,
}

impl GridState {
    fn new(id: u64) -> Self {
        Self {
            id,
            callback: None,
            emits: Emits::default(),
            focus: None,
            columns: Vec::new(),
            resized: HashMap::new(),
            layout: ColumnLayout::new(&[], 0),
            row_count: 0,
            row_height: DEFAULT_ROW_HEIGHT,
            frozen: 0,
            overdraw: DEFAULT_OVERDRAW,
            theme: Theme::dark(),
            font_family: None,
            font_size: None,
            rows: Vec::new(),
            scroll: (0.0, 0.0),
            bounds: None,
            selection: Vec::new(),
            reveal: None,
            drag: None,
            reported_scroll: None,
            reported_need: None,
            reported_selection: Vec::new(),
        }
    }

    fn relayout(&mut self) {
        let widths: Vec<f64> = self
            .columns
            .iter()
            .map(|column| self.resized.get(&column.key).copied().unwrap_or(column.width))
            .collect();
        self.layout = ColumnLayout::new(&widths, self.frozen);
    }

    fn set_columns(&mut self, columns: Vec<ColumnDef>) {
        // A width the app changed wins over one the user dragged.
        for column in &columns {
            let before = self.columns.iter().find(|old| old.key == column.key);
            if before.is_none_or(|old| old.width != column.width) {
                self.resized.remove(&column.key);
            }
        }
        self.resized
            .retain(|key, _| columns.iter().any(|column| &column.key == key));
        self.columns = columns;
        self.relayout();
    }

    fn header_height(&self) -> f64 {
        self.row_height
    }

    fn size(&self) -> Option<(f64, f64)> {
        let bounds = self.bounds?;
        Some((
            f64::from(f32::from(bounds.size.width)),
            f64::from(f32::from(bounds.size.height)),
        ))
    }

    /// The body's viewport: what scrolls, right of the frozen columns and
    /// below the header.
    fn viewport(&self, width: f64, height: f64) -> (f64, f64) {
        (
            (width - self.layout.frozen_width()).max(0.0),
            (height - self.header_height()).max(0.0),
        )
    }

    fn content(&self) -> (f64, f64) {
        (
            self.layout.scrolling_width(),
            self.row_count as f64 * self.row_height,
        )
    }

    fn max_scroll(&self, width: f64, height: f64) -> (f64, f64) {
        let (view_x, view_y) = self.viewport(width, height);
        let (content_x, content_y) = self.content();
        ((content_x - view_x).max(0.0), (content_y - view_y).max(0.0))
    }

    fn clamp_scroll(&mut self) {
        let Some((width, height)) = self.size() else {
            self.scroll = (self.scroll.0.max(0.0), self.scroll.1.max(0.0));
            return;
        };
        let (max_x, max_y) = self.max_scroll(width, height);
        self.scroll = (self.scroll.0.clamp(0.0, max_x), self.scroll.1.clamp(0.0, max_y));
    }

    fn loaded(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(Option::is_some)
    }

    fn last_cell(&self) -> Option<CellPos> {
        Some(CellPos {
            row: self.row_count.checked_sub(1)?,
            column: self.layout.len().checked_sub(1)?,
        })
    }

    fn clamp_cell(&self, cell: CellPos) -> Option<CellPos> {
        let last = self.last_cell()?;
        Some(CellPos {
            row: cell.row.min(last.row),
            column: cell.column.min(last.column),
        })
    }

    /// Scroll `cell` into view now, or once the grid has a size.
    fn reveal_cell(&mut self, cell: CellPos) {
        let Some((width, height)) = self.size() else {
            self.reveal = Some(cell);
            return;
        };
        let (_, view_y) = self.viewport(width, height);
        self.scroll.0 = self.layout.reveal(cell.column, self.scroll.0, width);
        self.scroll.1 = reveal_row(cell.row, self.scroll.1, view_y, self.row_height);
        self.clamp_scroll();
    }

    // ── Rows ──

    fn set_rows(&mut self, args: &serde_json::Value) -> Result<(), String> {
        let start = args
            .get("start")
            .and_then(|v| v.as_u64())
            .ok_or("start must be a non-negative integer")? as usize;
        let rows = args
            .get("rows")
            .and_then(|v| v.as_array())
            .ok_or("rows must be an array")?;
        let parsed = rows.iter().map(Row::from_json).collect::<Result<Vec<_>, _>>()?;
        let end = start + parsed.len();
        if self.rows.len() < end {
            self.rows.resize_with(end, || None);
        }
        for (slot, row) in self.rows[start..end].iter_mut().zip(parsed) {
            *slot = Some(row);
        }
        Ok(())
    }

    fn clear_rows(&mut self, args: &serde_json::Value) -> Result<(), String> {
        if args.is_null() {
            self.rows = Vec::new();
            return Ok(());
        }
        let bound = |key: &str| {
            args.get(key)
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .ok_or_else(|| format!("range.{key} must be a non-negative integer"))
        };
        let (start, end) = (bound("start")?, bound("end")?);
        if end < start {
            return Err("range ends before it starts".into());
        }
        let end = end.min(self.rows.len());
        for slot in self.rows.get_mut(start.min(end)..end).into_iter().flatten() {
            *slot = None;
        }
        Ok(())
    }

    // ── Selection ──

    fn selection_json(&self) -> serde_json::Value {
        let cell = |cell: CellPos| serde_json::json!({ "row": cell.row, "column": cell.column });
        self.selection
            .iter()
            .map(|range| serde_json::json!({ "anchor": cell(range.anchor), "head": cell(range.head) }))
            .collect()
    }

    fn set_selection(&mut self, args: &serde_json::Value) -> Result<(), String> {
        let ranges = args
            .get("ranges")
            .and_then(|v| v.as_array())
            .ok_or("ranges must be an array")?;
        let cell = |value: Option<&serde_json::Value>, path: &str| -> Result<CellPos, String> {
            let index = |key: &str| {
                value
                    .and_then(|v| v.get(key))
                    .and_then(|v| v.as_u64())
                    .map(|v| v as usize)
                    .ok_or_else(|| format!("{path}.{key} must be a non-negative integer"))
            };
            Ok(CellPos {
                row: index("row")?,
                column: index("column")?,
            })
        };
        let mut selection = Vec::with_capacity(ranges.len());
        for (index, range) in ranges.iter().enumerate() {
            let anchor = cell(range.get("anchor"), &format!("ranges[{index}].anchor"))?;
            let head = cell(range.get("head"), &format!("ranges[{index}].head"))?;
            // A range outside the grid is clamped into it; none fit an empty one.
            if let (Some(anchor), Some(head)) = (self.clamp_cell(anchor), self.clamp_cell(head)) {
                selection.push(CellRange { anchor, head });
            }
        }
        self.selection = selection;
        let reveal = args.get("reveal").and_then(|v| v.as_bool()).unwrap_or(false);
        if let Some(head) = reveal.then(|| self.selection.last().map(|range| range.head)).flatten() {
            self.reveal_cell(head);
        }
        Ok(())
    }

    fn selected(&self, row: usize, column: usize) -> bool {
        self.selection.iter().any(|range| range.contains(row, column))
    }

    /// The selected cells of loaded rows as TSV, one range after another.
    fn selection_tsv(&self) -> String {
        let mut out = String::new();
        for range in &self.selection {
            for row in range.rows() {
                let Some(Some(data)) = self.rows.get(row) else {
                    continue;
                };
                for (index, column) in range.columns().enumerate() {
                    if index > 0 {
                        out.push('\t');
                    }
                    if let Some(Cell::Text(text)) = data.cell(column) {
                        tsv_field(text, &mut out);
                    }
                }
                out.push('\n');
            }
        }
        out
    }

    /// Move the primary range's head by `to`, extending the range when
    /// `extend`, else collapsing the selection onto the new cell.
    fn move_head(&mut self, to: impl FnOnce(CellPos, &Self) -> CellPos, extend: bool) {
        let Some(last) = self.last_cell() else {
            return;
        };
        let current = self.selection.last().copied();
        let head = current.map_or(CellPos::default(), |range| range.head);
        let target = to(head, self);
        let target = CellPos {
            row: target.row.min(last.row),
            column: target.column.min(last.column),
        };
        match current {
            Some(range) if extend => {
                *self.selection.last_mut().unwrap() = CellRange { head: target, ..range };
            }
            _ => self.selection = vec![CellRange::at(target)],
        }
        self.reveal_cell(target);
    }

    fn page_rows(&self) -> usize {
        let Some((width, height)) = self.size() else {
            return 1;
        };
        let (_, view_y) = self.viewport(width, height);
        ((view_y / self.row_height).floor() as usize).max(1)
    }

    /// Handle a key; true when the grid used it.
    fn key_down(&mut self, event: &KeyDownEvent, cx: &mut App) -> bool {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let extend = modifiers.shift;
        let jump = crate::secondary_held(modifiers);
        let page = self.page_rows();
        match keystroke.key.as_str() {
            "up" if jump => self.move_head(|cell, _| CellPos { row: 0, ..cell }, extend),
            "up" => self.move_head(|cell, _| CellPos { row: cell.row.saturating_sub(1), ..cell }, extend),
            "down" if jump => self.move_head(|cell, _| CellPos { row: usize::MAX, ..cell }, extend),
            "down" => self.move_head(|cell, _| CellPos { row: cell.row + 1, ..cell }, extend),
            "left" if jump => self.move_head(|cell, _| CellPos { column: 0, ..cell }, extend),
            "left" => self.move_head(
                |cell, _| CellPos { column: cell.column.saturating_sub(1), ..cell },
                extend,
            ),
            "right" if jump => self.move_head(|cell, _| CellPos { column: usize::MAX, ..cell }, extend),
            "right" => self.move_head(|cell, _| CellPos { column: cell.column + 1, ..cell }, extend),
            "pageup" => self.move_head(
                |cell, _| CellPos { row: cell.row.saturating_sub(page), ..cell },
                extend,
            ),
            "pagedown" => self.move_head(|cell, _| CellPos { row: cell.row + page, ..cell }, extend),
            "home" if jump => self.move_head(|_, _| CellPos::default(), extend),
            "home" => self.move_head(|cell, _| CellPos { column: 0, ..cell }, extend),
            "end" if jump => self.move_head(|_, _| CellPos { row: usize::MAX, column: usize::MAX }, extend),
            "end" => self.move_head(|cell, _| CellPos { column: usize::MAX, ..cell }, extend),
            "a" if jump => {
                if let Some(last) = self.last_cell() {
                    self.selection = vec![CellRange {
                        anchor: CellPos::default(),
                        head: last,
                    }];
                }
            }
            "c" if jump => {
                if !self.selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.selection_tsv()));
                }
            }
            _ => return false,
        }
        true
    }

    // ── Pointer ──

    /// The cell under grid point (`x`, `y`) in the body, clamped into the
    /// grid; `None` over the header or an empty grid.
    fn cell_at(&self, x: f64, y: f64) -> Option<CellPos> {
        let last = self.last_cell()?;
        let row = ((y - self.header_height() + self.scroll.1) / self.row_height).floor();
        let column = match self.layout.at(x.max(0.0), self.scroll.0) {
            Some(column) => column,
            None => last.column,
        };
        Some(CellPos {
            row: (row.max(0.0) as usize).min(last.row),
            column,
        })
    }

    /// The body cell at grid point (`x`, `y`): `None` over the header, a
    /// scrollbar, or the empty space past the last row or column.
    fn cell_under(&self, x: f64, y: f64) -> Option<CellPos> {
        let (width, height) = self.size()?;
        let ((bar_x, _), (bar_y, _)) = self.scrollbar_tracks(width, height);
        if self.vertical_thumb(width, height).is_some() && x >= bar_x
            || self.horizontal_thumb(width, height).is_some() && y >= bar_y
        {
            return None;
        }
        let body_y = y - self.header_height();
        if body_y < 0.0 {
            return None;
        }
        let row = ((body_y + self.scroll.1) / self.row_height).floor() as usize;
        let column = self.layout.at(x, self.scroll.0)?;
        (row < self.row_count).then_some(CellPos { row, column })
    }

    /// Where the scrollbars' tracks are, in grid coordinates:
    /// (vertical x, horizontal y), and their lengths.
    fn scrollbar_tracks(&self, width: f64, height: f64) -> ((f64, f64), (f64, f64)) {
        let header = self.header_height();
        let frozen = self.layout.frozen_width();
        let vertical = (width - SCROLLBAR_WIDTH - SCROLLBAR_INSET, height - header);
        let horizontal = (height - SCROLLBAR_WIDTH - SCROLLBAR_INSET, width - frozen);
        (vertical, horizontal)
    }

    fn vertical_thumb(&self, width: f64, height: f64) -> Option<Thumb> {
        let (_, view_y) = self.viewport(width, height);
        let ((_, track), _) = self.scrollbar_tracks(width, height);
        thumb(track, view_y, self.content().1, self.scroll.1)
    }

    fn horizontal_thumb(&self, width: f64, height: f64) -> Option<Thumb> {
        let (view_x, _) = self.viewport(width, height);
        let (_, (_, track)) = self.scrollbar_tracks(width, height);
        thumb(track, view_x, self.content().0, self.scroll.0)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent) {
        let Some(bounds) = self.bounds else {
            return;
        };
        let Some((width, height)) = self.size() else {
            return;
        };
        let x = f64::from(f32::from(event.position.x - bounds.origin.x));
        let y = f64::from(f32::from(event.position.y - bounds.origin.y));
        let header = self.header_height();
        let frozen = self.layout.frozen_width();
        let ((bar_x, _), (bar_y, _)) = self.scrollbar_tracks(width, height);

        if let Some(thumb) = self.vertical_thumb(width, height).filter(|_| x >= bar_x && y >= header) {
            let along = y - header;
            let grab = if (thumb.start..thumb.start + thumb.len).contains(&along) {
                along - thumb.start
            } else {
                thumb.len / 2.0
            };
            self.drag = Some(Drag::VerticalThumb { grab });
            self.drag_vertical_thumb(along, grab);
            return;
        }
        if let Some(thumb) = self.horizontal_thumb(width, height).filter(|_| y >= bar_y && x >= frozen) {
            let along = x - frozen;
            let grab = if (thumb.start..thumb.start + thumb.len).contains(&along) {
                along - thumb.start
            } else {
                thumb.len / 2.0
            };
            self.drag = Some(Drag::HorizontalThumb { grab });
            self.drag_horizontal_thumb(along, grab);
            return;
        }
        if y < header {
            if let Some(column) = self.layout.edge_at(x, self.scroll.0, RESIZE_GRIP) {
                self.drag = Some(Drag::Resize {
                    column,
                    from: f64::from(f32::from(event.position.x)),
                    width: self.layout.width(column),
                });
                return;
            }
            // A header press selects whole columns.
            let (Some(column), Some(last)) = (self.layout.at(x, self.scroll.0), self.last_cell()) else {
                return;
            };
            let top = CellPos { row: 0, column };
            let bottom = CellPos { row: last.row, column };
            self.press(top, bottom, event.modifiers.shift, crate::secondary_held(event.modifiers));
            self.drag = Some(Drag::Select { header: true });
            return;
        }
        let Some(cell) = self.cell_at(x, y) else {
            return;
        };
        self.press(cell, cell, event.modifiers.shift, crate::secondary_held(event.modifiers));
        self.drag = Some(Drag::Select { header: false });
        if event.click_count == 2 && self.emits.cell_double_click && self.cell_under(x, y) == Some(cell) {
            self.emit_cell_event("cellDoubleClick", cell, event);
        }
    }

    /// A right press on a cell: select it unless it is already selected, so
    /// a menu acts on what the user pointed at, and report it. False when
    /// the press is not over a cell or nothing listens.
    fn context_menu(&mut self, event: &MouseDownEvent) -> bool {
        let Some(bounds) = self.bounds else {
            return false;
        };
        let x = f64::from(f32::from(event.position.x - bounds.origin.x));
        let y = f64::from(f32::from(event.position.y - bounds.origin.y));
        let Some(cell) = self.cell_under(x, y).filter(|_| self.emits.cell_context_menu) else {
            return false;
        };
        if !self.selection.iter().any(|range| range.contains(cell.row, cell.column)) {
            self.selection = vec![CellRange::at(cell)];
        }
        self.emit_cell_event("cellContextMenu", cell, event);
        true
    }

    fn emit_cell_event(&self, event_type: &str, cell: CellPos, event: &MouseDownEvent) {
        emit_event_full(&self.callback, self.id, event_type, |payload| {
            payload.row = Some(cell.row as f64);
            payload.column = Some(cell.column as f64);
            payload.x = Some(f64::from(f32::from(event.position.x)));
            payload.y = Some(f64::from(f32::from(event.position.y)));
            payload.button = Some(match event.button {
                MouseButton::Right => 2,
                MouseButton::Middle => 1,
                _ => 0,
            });
            payload.click_count = Some(event.click_count as u32);
        });
    }

    /// Select from a press: `anchor`..`head` alone, as a new range (`add`),
    /// or as the primary range's new head (`extend`).
    fn press(&mut self, anchor: CellPos, head: CellPos, extend: bool, add: bool) {
        match self.selection.last_mut() {
            Some(range) if extend => range.head = head,
            _ if add => self.selection.push(CellRange { anchor, head }),
            _ => self.selection = vec![CellRange { anchor, head }],
        }
    }

    fn drag_vertical_thumb(&mut self, along: f64, grab: f64) {
        let Some((width, height)) = self.size() else {
            return;
        };
        let Some(thumb) = self.vertical_thumb(width, height) else {
            return;
        };
        let (_, view_y) = self.viewport(width, height);
        let ((_, track), _) = self.scrollbar_tracks(width, height);
        self.scroll.1 = offset_for_thumb(track, thumb.len, view_y, self.content().1, along - grab);
    }

    fn drag_horizontal_thumb(&mut self, along: f64, grab: f64) {
        let Some((width, height)) = self.size() else {
            return;
        };
        let Some(thumb) = self.horizontal_thumb(width, height) else {
            return;
        };
        let (view_x, _) = self.viewport(width, height);
        let (_, (_, track)) = self.scrollbar_tracks(width, height);
        self.scroll.0 = offset_for_thumb(track, thumb.len, view_x, self.content().0, along - grab);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent) -> bool {
        let (Some(drag), Some(bounds)) = (self.drag, self.bounds) else {
            return false;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_drag();
            return true;
        }
        let x = f64::from(f32::from(event.position.x - bounds.origin.x));
        let y = f64::from(f32::from(event.position.y - bounds.origin.y));
        match drag {
            Drag::Select { header } => {
                let Some(range) = self.selection.last_mut().copied() else {
                    return false;
                };
                let head = if header {
                    match self.layout.at(x.max(0.0), self.scroll.0) {
                        Some(column) => CellPos { column, ..range.head },
                        None => range.head,
                    }
                } else {
                    match self.cell_at(x, y) {
                        Some(cell) => cell,
                        None => return false,
                    }
                };
                if head == range.head {
                    return false;
                }
                *self.selection.last_mut().unwrap() = CellRange { head, ..range };
            }
            Drag::Resize { column, from, width } => {
                let to = (width + f64::from(f32::from(event.position.x)) - from).max(MIN_COLUMN_WIDTH);
                let Some(key) = self.columns.get(column).map(|column| column.key.clone()) else {
                    return false;
                };
                self.resized.insert(key, to);
                self.relayout();
            }
            Drag::VerticalThumb { grab } => self.drag_vertical_thumb(y - self.header_height(), grab),
            Drag::HorizontalThumb { grab } => {
                self.drag_horizontal_thumb(x - self.layout.frozen_width(), grab)
            }
        }
        true
    }

    fn end_drag(&mut self) {
        if let Some(Drag::Resize { column, width, .. }) = self.drag.take() {
            let now = self.layout.width(column);
            if now != width && self.emits.column_resize {
                emit_event_full(&self.callback, self.id, "columnResize", |payload| {
                    payload.column = Some(column as f64);
                    payload.width = Some(now);
                });
            }
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent) -> bool {
        let delta = event.delta.pixel_delta(px(self.row_height as f32));
        let before = self.scroll;
        self.scroll.0 -= f64::from(f32::from(delta.x));
        self.scroll.1 -= f64::from(f32::from(delta.y));
        self.clamp_scroll();
        self.scroll != before
    }

    // ── Frame ──

    /// Lay the grid out at `bounds` and report what changed since the last
    /// frame: the scroll position, the rows it needs and the selection.
    fn prepaint(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = Some(bounds);
        if let Some(cell) = self.reveal.take() {
            self.reveal_cell(cell);
        }
        self.clamp_scroll();
        let (width, height) = self.size().unwrap_or_default();

        let (max_x, max_y) = self.max_scroll(width, height);
        let scroll = [self.scroll.0, self.scroll.1, max_x, max_y];
        if self.reported_scroll != Some(scroll) {
            self.reported_scroll = Some(scroll);
            if self.emits.scroll_change {
                emit_event_full(&self.callback, self.id, "scrollChange", |payload| {
                    payload.scroll_x = Some(scroll[0]);
                    payload.scroll_y = Some(scroll[1]);
                    payload.max_scroll_x = Some(scroll[2]);
                    payload.max_scroll_y = Some(scroll[3]);
                });
            }
        }

        let (_, view_y) = self.viewport(width, height);
        let visible = visible_rows(self.scroll.1, view_y, self.row_height, self.row_count);
        let need = needed_rows(visible, self.overdraw, self.row_count, |row| self.loaded(row));
        if self.reported_need != need {
            if let Some(range) = need.clone().filter(|_| self.emits.need_rows) {
                emit_event_full(&self.callback, self.id, "needRows", |payload| {
                    payload.range_start = Some(range.start as f64);
                    payload.range_end = Some(range.end as f64);
                });
            }
            self.reported_need = need;
        }

        if self.reported_selection != self.selection {
            self.reported_selection = self.selection.clone();
            if self.emits.selection_change {
                let ranges = self
                    .selection
                    .iter()
                    .map(|range| CellRangePayload {
                        anchor_row: range.anchor.row as f64,
                        anchor_column: range.anchor.column as f64,
                        head_row: range.head.row as f64,
                        head_column: range.head.column as f64,
                    })
                    .collect();
                emit_event_full(&self.callback, self.id, "selectionChange", |payload| {
                    payload.cell_ranges = Some(ranges);
                });
            }
        }
    }

    /// Header edges that resize a column, as grid-coordinate x positions.
    /// A visible scrolled column always ends right of the frozen ones.
    fn resize_edges(&self, width: f64) -> Vec<f64> {
        (0..self.layout.frozen())
            .chain(self.layout.visible(self.scroll.0, width))
            .map(|column| self.layout.left(column, self.scroll.0) + self.layout.width(column))
            .collect()
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (width, height) = self.size().unwrap_or_default();
        let theme = &self.theme;
        let header = self.header_height();
        let frozen_width = self.layout.frozen_width();
        let at = |x: f64, y: f64, w: f64, h: f64| {
            Bounds::new(
                bounds.origin + point(px(x as f32), px(y as f32)),
                size(px(w.max(0.0) as f32), px(h.max(0.0) as f32)),
            )
        };

        let base = window.text_style();
        let family: SharedString = self
            .font_family
            .clone()
            .unwrap_or_else(|| theme.font_sans.clone())
            .into();
        let font = Font {
            family,
            ..base.font()
        };
        let header_font = Font {
            weight: FontWeight::SEMIBOLD,
            ..font.clone()
        };
        let font_size = px(self.font_size.unwrap_or(DEFAULT_FONT_SIZE));
        let painter = CellPainter {
            font,
            font_size,
            row_height: px(self.row_height as f32),
        };

        window.paint_quad(fill(bounds, theme.bg));
        let (_, view_y) = self.viewport(width, height);
        let rows = visible_rows(self.scroll.1, view_y, self.row_height, self.row_count);
        let scrolled = self.layout.visible(self.scroll.0, width);
        let frozen = 0..self.layout.frozen();
        let row_top = |row: usize| header + row as f64 * self.row_height - self.scroll.1;
        let selection_wash = with_alpha(theme.accent, 0.22);
        let header_bg = with_alpha(theme.text, 0.05);
        let placeholder = with_alpha(theme.text_faint, 0.18);

        // Body, then frozen columns over it, then the header over both.
        let regions = [
            (scrolled.clone(), at(frozen_width, header, width - frozen_width, view_y)),
            (frozen.clone(), at(0.0, header, frozen_width, view_y)),
        ];
        for (columns, clip) in &regions {
            if columns.is_empty() {
                continue;
            }
            window.with_content_mask(Some(ContentMask { bounds: *clip }), |window| {
                for row in rows.clone() {
                    let top = row_top(row);
                    let data = self.rows.get(row).and_then(Option::as_ref);
                    for column in columns.clone() {
                        let left = self.layout.left(column, self.scroll.0);
                        let cell_width = self.layout.width(column);
                        let cell = at(left, top, cell_width, self.row_height);
                        if self.selected(row, column) {
                            window.paint_quad(fill(cell, selection_wash));
                        }
                        match data {
                            None => {
                                let bar = at(
                                    left + CELL_PADDING,
                                    top + self.row_height / 2.0 - 3.0,
                                    (cell_width - 2.0 * CELL_PADDING) * 0.6,
                                    6.0,
                                );
                                window.paint_quad(gpui::quad(
                                    bar,
                                    px(3.0),
                                    placeholder,
                                    px(0.0),
                                    gpui::transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            }
                            Some(data) => {
                                let align = self.columns[column].align;
                                match data.cell(column) {
                                    Some(Cell::Text(text)) => {
                                        painter.paint(text, theme.text, align, cell, window, cx)
                                    }
                                    Some(Cell::Null) => {
                                        painter.paint("NULL", theme.text_faint, align, cell, window, cx)
                                    }
                                    None => {}
                                }
                            }
                        }
                    }
                }
                // Grid lines.
                for row in rows.clone() {
                    let bottom = row_top(row) + self.row_height - 1.0;
                    window.paint_quad(fill(at(0.0, bottom, width, 1.0), theme.border));
                }
                for column in columns.clone() {
                    let right = self.layout.left(column, self.scroll.0) + self.layout.width(column) - 1.0;
                    window.paint_quad(fill(at(right, header, 1.0, view_y), theme.border));
                }
            });
        }

        // The header row, scrolled columns then frozen ones.
        let header_painter = CellPainter {
            font: header_font,
            ..painter
        };
        let header_regions = [
            (scrolled.clone(), at(frozen_width, 0.0, width - frozen_width, header)),
            (frozen.clone(), at(0.0, 0.0, frozen_width, header)),
        ];
        for (columns, clip) in &header_regions {
            if columns.is_empty() {
                continue;
            }
            window.with_content_mask(Some(ContentMask { bounds: *clip }), |window| {
                window.paint_quad(fill(*clip, theme.bg));
                window.paint_quad(fill(*clip, header_bg));
                for column in columns.clone() {
                    let left = self.layout.left(column, self.scroll.0);
                    let cell_width = self.layout.width(column);
                    let cell = at(left, 0.0, cell_width, header);
                    let def = &self.columns[column];
                    header_painter.paint(&def.title, theme.text_muted, def.align, cell, window, cx);
                    window.paint_quad(fill(at(left + cell_width - 1.0, 0.0, 1.0, header), theme.border));
                }
            });
        }
        window.paint_quad(fill(at(0.0, header - 1.0, width, 1.0), theme.border));
        if frozen_width > 0.0 {
            window.paint_quad(fill(at(frozen_width - 1.0, 0.0, 1.0, height), theme.text_faint));
        }

        // The primary range's head, outlined where it shows.
        if let Some(head) = self.selection.last().map(|range| range.head) {
            if rows.contains(&head.row)
                && (frozen.contains(&head.column) || scrolled.contains(&head.column))
            {
                let clip = if head.column < self.layout.frozen() {
                    at(0.0, header, frozen_width, view_y)
                } else {
                    at(frozen_width, header, width - frozen_width, view_y)
                };
                let cell = at(
                    self.layout.left(head.column, self.scroll.0),
                    row_top(head.row),
                    self.layout.width(head.column),
                    self.row_height,
                );
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    window.paint_quad(outline(cell, theme.accent, BorderStyle::Solid));
                });
            }
        }

        // Overlay scrollbars.
        let thumb_color = with_alpha(theme.text, 0.28);
        let ((bar_x, _), (bar_y, _)) = self.scrollbar_tracks(width, height);
        if let Some(thumb) = self.vertical_thumb(width, height) {
            let bar = at(bar_x, header + thumb.start, SCROLLBAR_WIDTH, thumb.len);
            window.paint_quad(gpui::quad(
                bar,
                px((SCROLLBAR_WIDTH / 2.0) as f32),
                thumb_color,
                px(0.0),
                gpui::transparent_black(),
                BorderStyle::Solid,
            ));
        }
        if let Some(thumb) = self.horizontal_thumb(width, height) {
            let bar = at(frozen_width + thumb.start, bar_y, thumb.len, SCROLLBAR_WIDTH);
            window.paint_quad(gpui::quad(
                bar,
                px((SCROLLBAR_WIDTH / 2.0) as f32),
                thumb_color,
                px(0.0),
                gpui::transparent_black(),
                BorderStyle::Solid,
            ));
        }
    }
}

/// Shapes and paints one cell's text, clipped to the cell.
#[derive(Clone)]
struct CellPainter {
    font: Font,
    font_size: Pixels,
    row_height: Pixels,
}

impl CellPainter {
    fn paint(
        &self,
        text: &str,
        color: Hsla,
        align: Align,
        cell: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if text.is_empty() {
            return;
        }
        let padding = px(CELL_PADDING as f32);
        let room = cell.size.width - padding * 2.0;
        if room <= px(0.0) {
            return;
        }
        // Shape no more characters than could show, one line of them.
        let max_chars = (f32::from(room) / (f32::from(self.font_size) * 0.25)).ceil() as usize + 1;
        let shown: String = text
            .chars()
            .take(max_chars)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let shown = SharedString::from(shown);
        let run = TextRun {
            len: shown.len(),
            font: self.font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(shown.clone(), self.font_size, &[run], None);
        let x = match align {
            Align::Start => cell.left() + padding,
            Align::End => cell.right() - padding - line.width.min(room),
            Align::Center => cell.left() + (cell.size.width - line.width.min(room)) / 2.0,
        };
        let text_bounds = Bounds::new(
            point(cell.left() + padding, cell.top()),
            size(room, cell.size.height),
        );
        window.with_content_mask(Some(ContentMask { bounds: text_bounds }), |window| {
            let _ = line.paint(
                point(x, cell.top() + (cell.size.height - self.row_height) / 2.0),
                self.row_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        });
        crate::text::log_painted_text(window, shown);
    }
}

// ── GPUI element ─────────────────────────────────────────────────────

/// Fills its parent and draws the grid at whatever size layout gives it.
struct GridBody {
    state: Rc<RefCell<GridState>>,
}

struct GridHitboxes {
    grid: Hitbox,
    edges: Vec<Hitbox>,
}

impl Element for GridBody {
    type RequestLayoutState = ();
    type PrepaintState = GridHitboxes;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Absolute and inset on every side, so it fills the grid element
        // whatever that element's display or size comes from.
        let mut style = Style::default();
        style.position = gpui::Position::Absolute;
        style.inset = gpui::Edges::all(px(0.0).into());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> GridHitboxes {
        let mut state = self.state.borrow_mut();
        state.prepaint(bounds);
        let header = px(state.header_height() as f32);
        let width = f64::from(f32::from(bounds.size.width));
        let edges = state
            .resize_edges(width)
            .into_iter()
            .map(|edge| {
                let edge = Bounds::new(
                    bounds.origin + point(px((edge - RESIZE_GRIP) as f32), px(0.0)),
                    size(px((2.0 * RESIZE_GRIP) as f32), header),
                );
                window.insert_hitbox(edge, HitboxBehavior::Normal)
            })
            .collect();
        GridHitboxes {
            grid: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            edges,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        hitboxes: &mut GridHitboxes,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.state.borrow().paint(bounds, window, cx);
        });
        for edge in &hitboxes.edges {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, edge);
        }
        if matches!(self.state.borrow().drag, Some(Drag::Resize { .. })) {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, &hitboxes.grid);
        }

        let grid = hitboxes.grid.clone();
        let state = self.state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != gpui::DispatchPhase::Bubble || !grid.is_hovered(window) {
                return;
            }
            let mut state = state.borrow_mut();
            match event.button {
                MouseButton::Left => state.mouse_down(event),
                // A right press elsewhere stays with the grid's ancestors.
                MouseButton::Right if state.context_menu(event) => {}
                _ => return,
            }
            if let Some(focus) = &state.focus {
                window.focus(focus, cx);
            }
            window.refresh();
            cx.stop_propagation();
        });
        let state = self.state.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _cx| {
            if phase == gpui::DispatchPhase::Bubble && state.borrow_mut().mouse_move(event) {
                window.refresh();
            }
        });
        let state = self.state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, _cx| {
            if phase != gpui::DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let mut state = state.borrow_mut();
            if state.drag.is_some() {
                state.end_drag();
                window.refresh();
            }
        });
        let grid = hitboxes.grid.clone();
        let state = self.state.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            // Wheel events reach every listener: only take the ones over the
            // grid, and let one that moves nothing chain to an ancestor.
            if phase == gpui::DispatchPhase::Bubble
                && grid.is_hovered(window)
                && state.borrow_mut().scroll_wheel(event)
            {
                window.refresh();
                cx.stop_propagation();
            }
        });
    }
}

// ── Custom element ───────────────────────────────────────────────────

struct DataGridElement {
    state: Rc<RefCell<GridState>>,
}

impl DataGridElement {
    fn new(id: u64) -> Self {
        Self {
            state: Rc::new(RefCell::new(GridState::new(id))),
        }
    }

    /// Bring the listeners and focus handle up to date.
    fn sync(
        &self,
        events: &HashSet<String>,
        callback: &Option<EventCallback>,
        focus: Option<&FocusHandle>,
        cx: &mut gpui::Context<crate::renderer::SoloView>,
    ) -> FocusHandle {
        let mut state = self.state.borrow_mut();
        state.callback = callback.clone();
        state.emits = Emits {
            need_rows: events.contains("needRows"),
            selection_change: events.contains("selectionChange"),
            column_resize: events.contains("columnResize"),
            scroll_change: events.contains("scrollChange"),
            cell_context_menu: events.contains("cellContextMenu"),
            cell_double_click: events.contains("cellDoubleClick"),
        };
        // The view's handle when it made one for this element's listeners.
        let focus = match (focus, &state.focus) {
            (Some(focus), _) => focus.clone(),
            (None, Some(own)) => own.clone(),
            (None, None) => cx.focus_handle(),
        };
        state.focus = Some(focus.clone());
        focus
    }
}

impl CustomElement for DataGridElement {
    fn render(
        &mut self,
        ctx: CustomRenderContext,
        _window: &mut Window,
        cx: &mut gpui::Context<crate::renderer::SoloView>,
    ) -> gpui::AnyElement {
        let focus = self.sync(ctx.events, ctx.event_callback, ctx.focus_handle, cx);
        {
            let mut state = self.state.borrow_mut();
            state.font_family = ctx.style.and_then(|style| style.font_family.clone());
            state.font_size = ctx.style.and_then(|style| style.font_size).map(|size| size as f32);
        }
        let state = self.state.clone();
        let mut grid = div()
            .id(SharedString::from(format!("__solo_data_grid_{}", ctx.id)))
            .relative()
            .overflow_hidden()
            .track_focus(&focus)
            .on_key_down(move |event, window, cx| {
                if state.borrow_mut().key_down(event, cx) {
                    window.refresh();
                    cx.stop_propagation();
                }
            })
            .child(crate::automation::bounds_tracker(ctx.id))
            .child(GridBody {
                state: self.state.clone(),
            });
        if let Some(style) = ctx.style {
            grid = crate::renderer::apply_styles(grid, style);
        }
        grid.into_any_element()
    }

    fn set_prop(&mut self, key: &str, value: serde_json::Value) {
        let mut state = self.state.borrow_mut();
        match key {
            "columns" => {
                let columns = value
                    .as_array()
                    .map(|columns| columns.iter().map(ColumnDef::from_json).collect())
                    .unwrap_or_default();
                if columns != state.columns {
                    state.set_columns(columns);
                }
            }
            "rowCount" => {
                state.row_count = value.as_f64().filter(|n| n.is_finite()).unwrap_or(0.0).max(0.0) as usize
            }
            "rowHeight" => {
                state.row_height = value
                    .as_f64()
                    .filter(|height| height.is_finite() && *height >= 1.0)
                    .unwrap_or(DEFAULT_ROW_HEIGHT)
            }
            "frozenColumns" => {
                let frozen = value.as_u64().unwrap_or(0) as usize;
                if frozen != state.frozen {
                    state.frozen = frozen;
                    state.relayout();
                }
            }
            "overdraw" => state.overdraw = value.as_u64().map_or(DEFAULT_OVERDRAW, |n| n as usize),
            "theme" => state.theme = Theme::from_prop(Some(&value)),
            _ => {}
        }
    }

    fn supported_props(&self) -> &[&str] {
        &["columns", "rowCount", "rowHeight", "frozenColumns", "overdraw", "theme"]
    }

    fn get_prop(&self, key: &str) -> Option<serde_json::Value> {
        let state = self.state.borrow();
        match key {
            "rowCount" => Some(state.row_count.into()),
            "rowHeight" => Some(state.row_height.into()),
            "frozenColumns" => Some(state.frozen.into()),
            "overdraw" => Some(state.overdraw.into()),
            _ => None,
        }
    }

    fn supported_events(&self) -> &[&str] {
        &[
            "needRows",
            "selectionChange",
            "columnResize",
            "scrollChange",
            "cellContextMenu",
            "cellDoubleClick",
        ]
    }

    fn destroy(&mut self) {
        let mut state = self.state.borrow_mut();
        state.rows = Vec::new();
        state.focus = None;
        state.callback = None;
    }

    fn call(
        &mut self,
        ctx: CustomCallContext,
        method: &str,
        args: serde_json::Value,
        _window: &mut Window,
        cx: &mut gpui::Context<crate::renderer::SoloView>,
    ) -> Result<serde_json::Value, String> {
        self.sync(ctx.events, ctx.event_callback, ctx.focus_handle, cx);
        let mut state = self.state.borrow_mut();
        match method {
            "setRows" => state.set_rows(&args).map(|()| serde_json::Value::Null),
            "clearRows" => state.clear_rows(&args).map(|()| serde_json::Value::Null),
            "getSelection" => Ok(state.selection_json()),
            "setSelection" => state.set_selection(&args).map(|()| serde_json::Value::Null),
            _ => Err(format!("<data-grid> has no method {method:?}")),
        }
    }

    fn scroll_offset(&self) -> Option<Point<Pixels>> {
        let (x, y) = self.state.borrow().scroll;
        // Native offsets are negative, as a ScrollHandle's.
        Some(point(px(0.0 - x as f32), px(0.0 - y as f32)))
    }

    fn scroll_to(&mut self, offset: Point<Pixels>) -> bool {
        let mut state = self.state.borrow_mut();
        state.scroll = (
            -f64::from(f32::from(offset.x)),
            -f64::from(f32::from(offset.y)),
        );
        state.clamp_scroll();
        true
    }

    fn scroll_to_item(&mut self, index: usize) -> bool {
        let mut state = self.state.borrow_mut();
        let column = state.selection.last().map_or(0, |range| range.head.column);
        if let Some(cell) = state.clamp_cell(CellPos { row: index, column }) {
            // Rows only: keep the horizontal offset.
            let scroll_x = state.scroll.0;
            state.reveal_cell(cell);
            if state.reveal.is_none() {
                state.scroll.0 = scroll_x;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> ColumnLayout {
        // Two frozen columns, 50 + 30, then five of 100.
        ColumnLayout::new(&[50.0, 30.0, 100.0, 100.0, 100.0, 100.0, 100.0], 2)
    }

    #[test]
    fn rows_in_view_at_any_offset() {
        assert_eq!(visible_rows(0.0, 100.0, 24.0, 1_000), 0..5);
        assert_eq!(visible_rows(12.0, 100.0, 24.0, 1_000), 0..5);
        assert_eq!(visible_rows(24.0, 96.0, 24.0, 1_000), 1..5);
        assert_eq!(visible_rows(0.0, 100.0, 24.0, 3), 0..3);
        assert_eq!(visible_rows(0.0, 0.0, 24.0, 3), 0..0);
        assert_eq!(visible_rows(0.0, 100.0, 24.0, 0), 0..0);
        // The last of a million rows, exactly: no f32 in the way.
        let last = 999_999.0 * 24.0;
        assert_eq!(visible_rows(last, 24.0, 24.0, 1_000_000), 999_999..1_000_000);
    }

    #[test]
    fn columns_in_view_skip_the_frozen_ones() {
        let layout = layout();
        assert_eq!(layout.frozen_width(), 80.0);
        assert_eq!(layout.scrolling_width(), 500.0);
        // 220 px wide: 140 px of scrolling view.
        assert_eq!(layout.visible(0.0, 220.0), 2..4);
        assert_eq!(layout.visible(100.0, 220.0), 3..5);
        assert_eq!(layout.visible(150.0, 220.0), 3..5);
        assert_eq!(layout.visible(150.0, 240.0), 3..6);
        assert_eq!(layout.visible(360.0, 220.0), 5..7);
        // Nothing but frozen columns fits.
        assert_eq!(layout.visible(0.0, 80.0), 2..2);
        assert_eq!(layout.visible(0.0, 40.0), 2..2);
    }

    #[test]
    fn columns_in_view_follow_a_resize() {
        let resized = ColumnLayout::new(&[50.0, 30.0, 300.0, 100.0, 100.0, 100.0, 100.0], 2);
        assert_eq!(resized.visible(0.0, 220.0), 2..3);
        assert_eq!(resized.visible(250.0, 220.0), 2..4);
        assert_eq!(resized.left(3, 250.0), 80.0 + 300.0 - 250.0);
    }

    #[test]
    fn no_frozen_columns() {
        let layout = ColumnLayout::new(&[100.0, 100.0, 100.0], 0);
        assert_eq!(layout.frozen_width(), 0.0);
        assert_eq!(layout.visible(50.0, 100.0), 0..2);
        assert_eq!(layout.at(10.0, 50.0), Some(0));
        assert_eq!(layout.at(60.0, 50.0), Some(1));
        assert_eq!(layout.at(260.0, 50.0), None);
    }

    #[test]
    fn hit_tests_frozen_then_scrolled_columns() {
        let layout = layout();
        assert_eq!(layout.at(10.0, 500.0), Some(0));
        assert_eq!(layout.at(60.0, 500.0), Some(1));
        // x 80 is the first scrolling pixel: content 80 + scroll.
        assert_eq!(layout.at(80.0, 0.0), Some(2));
        assert_eq!(layout.at(80.0, 100.0), Some(3));
        assert_eq!(layout.at(-1.0, 0.0), None);
    }

    #[test]
    fn finds_the_edge_to_resize() {
        let layout = layout();
        assert_eq!(layout.edge_at(49.0, 0.0, 4.0), Some(0));
        assert_eq!(layout.edge_at(81.0, 0.0, 4.0), Some(1));
        assert_eq!(layout.edge_at(178.0, 0.0, 4.0), Some(2));
        assert_eq!(layout.edge_at(130.0, 0.0, 4.0), None);
        // Scrolled 95: column 2 ends at 85, column 3 at 185.
        assert_eq!(layout.edge_at(86.0, 95.0, 4.0), Some(2));
        assert_eq!(layout.edge_at(183.0, 95.0, 4.0), Some(3));
        // Scrolled 99: column 2 ends at 81, but that edge is the frozen one's.
        assert_eq!(layout.edge_at(81.0, 99.0, 4.0), Some(1));
    }

    #[test]
    fn reveals_a_column_with_the_least_scroll() {
        let layout = layout();
        // 140 px of scrolling view.
        assert_eq!(layout.reveal(3, 0.0, 220.0), 60.0);
        assert_eq!(layout.reveal(2, 60.0, 220.0), 0.0);
        assert_eq!(layout.reveal(3, 60.0, 220.0), 60.0);
        assert_eq!(layout.reveal(0, 60.0, 220.0), 60.0);
        // Wider than the view: show its start.
        assert_eq!(layout.reveal(4, 0.0, 150.0), 200.0);
    }

    #[test]
    fn reveals_a_row_with_the_least_scroll() {
        assert_eq!(reveal_row(10, 0.0, 100.0, 24.0), 264.0 - 100.0);
        assert_eq!(reveal_row(1, 100.0, 100.0, 24.0), 24.0);
        assert_eq!(reveal_row(5, 100.0, 100.0, 24.0), 100.0);
    }

    #[test]
    fn needs_the_unloaded_rows_around_the_view() {
        let loaded = |row: usize| (100..200).contains(&row);
        assert_eq!(needed_rows(120..150, 10, 1_000, loaded), None);
        assert_eq!(needed_rows(120..150, 30, 1_000, loaded), Some(90..100));
        assert_eq!(needed_rows(190..220, 5, 1_000, loaded), Some(200..225));
        assert_eq!(needed_rows(0..10, 5, 12, |_| false), Some(0..12));
        assert_eq!(needed_rows(0..0, 5, 12, |_| false), None);
        // Loaded rows inside the range stay inside it.
        assert_eq!(needed_rows(90..210, 0, 1_000, loaded), Some(90..210));
    }

    #[test]
    fn thumb_tracks_the_offset() {
        assert_eq!(thumb(100.0, 100.0, 100.0, 0.0), None);
        assert_eq!(thumb(100.0, 100.0, 400.0, 0.0), Some(Thumb { start: 0.0, len: 25.0 }));
        assert_eq!(thumb(100.0, 100.0, 400.0, 300.0), Some(Thumb { start: 75.0, len: 25.0 }));
        // A million rows still get a thumb you can grab.
        let tiny = thumb(500.0, 500.0, 24_000_000.0, 0.0).unwrap();
        assert_eq!(tiny.len, MIN_THUMB);
        assert_eq!(offset_for_thumb(100.0, 25.0, 100.0, 400.0, 75.0), 300.0);
        assert_eq!(offset_for_thumb(100.0, 25.0, 100.0, 400.0, 500.0), 300.0);
    }

    #[test]
    fn stores_cells_and_nulls() {
        let row = Row::from_json(&serde_json::json!(["a", null, "", "dé"])).unwrap();
        assert!(matches!(row.cell(0), Some(Cell::Text("a"))));
        assert!(matches!(row.cell(1), Some(Cell::Null)));
        assert!(matches!(row.cell(2), Some(Cell::Text(""))));
        assert!(matches!(row.cell(3), Some(Cell::Text("dé"))));
        assert!(row.cell(4).is_none());
        assert!(Row::from_json(&serde_json::json!([1])).is_err());
    }

    #[test]
    fn copies_loaded_rows_as_tsv() {
        let mut state = GridState::new(1);
        state.set_columns(
            ["a", "b", "c"]
                .iter()
                .map(|key| ColumnDef::from_json(&serde_json::json!({ "key": key })))
                .collect(),
        );
        state.row_count = 4;
        state
            .set_rows(&serde_json::json!({
                "start": 0,
                "rows": [["1", "x\ty", "z"], ["2", null, "say \"hi\""]]
            }))
            .unwrap();
        state
            .set_rows(&serde_json::json!({ "start": 3, "rows": [["4", "w", "v"]] }))
            .unwrap();
        state.selection = vec![CellRange {
            anchor: CellPos { row: 3, column: 2 },
            head: CellPos { row: 0, column: 1 },
        }];
        assert_eq!(state.selection_tsv(), "\"x\ty\"\tz\n\t\"say \"\"hi\"\"\"\nw\tv\n");
    }

    #[test]
    fn a_dragged_width_survives_until_the_app_changes_it() {
        let mut state = GridState::new(1);
        let columns = |width: f64| {
            vec![ColumnDef::from_json(&serde_json::json!({ "key": "a", "width": width }))]
        };
        state.set_columns(columns(100.0));
        state.resized.insert("a".into(), 180.0);
        state.relayout();
        state.set_columns(columns(100.0));
        assert_eq!(state.layout.width(0), 180.0);
        state.set_columns(columns(140.0));
        assert_eq!(state.layout.width(0), 140.0);
    }

    #[test]
    fn keyboard_moves_and_extends_the_selection() {
        let mut state = GridState::new(1);
        state.set_columns(
            (0..5)
                .map(|n| ColumnDef::from_json(&serde_json::json!({ "key": n.to_string() })))
                .collect(),
        );
        state.row_count = 100;
        state.move_head(|cell, _| CellPos { row: cell.row + 1, ..cell }, false);
        assert_eq!(state.selection, vec![CellRange::at(CellPos { row: 1, column: 0 })]);
        state.move_head(|cell, _| CellPos { column: usize::MAX, ..cell }, true);
        assert_eq!(
            state.selection,
            vec![CellRange {
                anchor: CellPos { row: 1, column: 0 },
                head: CellPos { row: 1, column: 4 },
            }]
        );
        // Unsized, the move waits to be revealed.
        assert_eq!(state.reveal, Some(CellPos { row: 1, column: 4 }));
    }
}
#[cfg(test)]
mod cell_event_tests {
    use super::*;
    use crate::element_tree::EventPayload;
    use std::sync::{Arc, Mutex};

    /// A 300 × 200 grid at the window origin: columns a, b, c of 100 px,
    /// 20 px rows, a 20 px header, and five rows, so nothing scrolls.
    fn grid() -> (GridState, Arc<Mutex<Vec<EventPayload>>>) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut state = GridState::new(7);
        state.callback = Some(Arc::new(move |payload| sink.lock().unwrap().push(payload)));
        state.emits.cell_context_menu = true;
        state.emits.cell_double_click = true;
        let columns = ["a", "b", "c"]
            .map(|key| ColumnDef::from_json(&serde_json::json!({ "key": key, "width": 100 })));
        state.set_columns(columns.to_vec());
        state.row_count = 5;
        state.row_height = 20.0;
        state.bounds = Some(Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(200.0))));
        (state, events)
    }

    fn press(button: MouseButton, click_count: usize, x: f32, y: f32) -> MouseDownEvent {
        MouseDownEvent {
            button,
            position: point(px(x), px(y)),
            modifiers: gpui::Modifiers::default(),
            click_count,
            first_mouse: false,
        }
    }

    fn cells(events: &Mutex<Vec<EventPayload>>) -> Vec<(String, f64, f64)> {
        events
            .lock()
            .unwrap()
            .iter()
            .map(|e| (e.event_type.clone(), e.row.unwrap(), e.column.unwrap()))
            .collect()
    }

    #[test]
    fn a_double_click_on_a_cell_reports_it() {
        let (mut state, events) = grid();
        state.mouse_down(&press(MouseButton::Left, 1, 150.0, 50.0));
        state.mouse_down(&press(MouseButton::Left, 2, 150.0, 50.0));
        // Over the header, and below the last row.
        state.mouse_down(&press(MouseButton::Left, 2, 150.0, 10.0));
        state.mouse_down(&press(MouseButton::Left, 2, 150.0, 150.0));
        assert_eq!(cells(&events), [("cellDoubleClick".into(), 1.0, 1.0)]);
        let event = &events.lock().unwrap()[0];
        assert_eq!((event.x, event.y, event.button), (Some(150.0), Some(50.0), Some(0)));
    }

    #[test]
    fn a_right_press_selects_the_cell_unless_it_is_selected() {
        let (mut state, events) = grid();
        state.selection = vec![CellRange { anchor: CellPos { row: 0, column: 0 }, head: CellPos { row: 2, column: 1 } }];
        // Inside the selection: it stays.
        assert!(state.context_menu(&press(MouseButton::Right, 1, 150.0, 30.0)));
        assert_eq!(state.selection.len(), 1);
        assert_eq!(state.selection[0].head, CellPos { row: 2, column: 1 });
        // Outside it: the cell alone.
        assert!(state.context_menu(&press(MouseButton::Right, 1, 250.0, 90.0)));
        assert_eq!(state.selection, vec![CellRange::at(CellPos { row: 3, column: 2 })]);
        // Not over a cell, or nobody listening: nothing happens.
        assert!(!state.context_menu(&press(MouseButton::Right, 1, 250.0, 10.0)));
        assert!(!state.context_menu(&press(MouseButton::Right, 1, 250.0, 190.0)));
        state.emits.cell_context_menu = false;
        assert!(!state.context_menu(&press(MouseButton::Right, 1, 50.0, 30.0)));
        assert_eq!(
            cells(&events),
            [("cellContextMenu".into(), 0.0, 1.0), ("cellContextMenu".into(), 3.0, 2.0)]
        );
        assert_eq!(events.lock().unwrap()[0].button, Some(2));
    }
}
