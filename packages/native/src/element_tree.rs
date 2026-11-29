/// Event types for Rust → JS communication.
/// Element IDs are f64 (JS numbers) — lossless for integers up to 2^53.
///
/// EventPayload is the single struct sent across the napi boundary for ALL
/// event types. Fields are optional — each event type populates only the
/// fields it needs. This avoids N different napi structs while keeping the
/// FFI surface small.
use napi_derive::napi;

/// Event payload sent back to JS when a user interacts with an element.
#[derive(Debug, Clone)]
#[napi(object)]
pub struct EventPayload {
    /// Numeric element ID (matches the ID assigned in JS via createElement).
    pub element_id: f64,

    /// Event type string — matches the key used in EVENT_PROPS on the JS side.
    /// e.g. "click", "mouseDown", "mouseEnter", "keyDown", "scroll", etc.
    pub event_type: String,

    // ── Mouse position ───────────────────────────────────────────────
    /// Mouse X position in window coordinates (pixels).
    pub x: Option<f64>,
    /// Mouse Y position in window coordinates (pixels).
    pub y: Option<f64>,

    // ── Mouse button ─────────────────────────────────────────────────
    /// Which mouse button: 0=left, 1=middle, 2=right.
    /// Populated for: mouseDown, mouseUp, click, mouseDownOutside, contextMenu.
    pub button: Option<u32>,

    /// Number of consecutive clicks (1=single, 2=double, 3=triple).
    /// Populated for: mouseDown, mouseUp, click.
    pub click_count: Option<u32>,

    /// Whether this is a right-click (convenience for click events).
    /// true when button==2 or ClickEvent::is_right_click().
    pub is_right_click: Option<bool>,

    /// Which mouse button is currently held during a mouseMove.
    /// Same encoding as `button`: 0=left, 1=middle, 2=right.
    /// Populated for: mouseMove.
    pub pressed_button: Option<u32>,

    // ── Keyboard ─────────────────────────────────────────────────────
    /// Key name, e.g. "a", "enter", "escape", "down", "left", "f1".
    /// Populated for: keyDown, keyUp.
    pub key: Option<String>,

    /// The character produced by the key press (e.g. "ß" for option-s).
    /// May differ from `key` when modifiers are active.
    /// Populated for: keyDown, keyUp.
    pub key_char: Option<String>,

    /// Whether this is a key-repeat event (key held down).
    /// Populated for: keyDown.
    pub is_held: Option<bool>,

    // ── Scroll ───────────────────────────────────────────────────────
    /// Scroll delta on the X axis (pixels or lines, see `precise`).
    /// Populated for: scroll.
    pub delta_x: Option<f64>,

    /// Scroll delta on the Y axis (pixels or lines, see `precise`).
    /// Populated for: scroll.
    pub delta_y: Option<f64>,

    /// true = pixel-precise (trackpad), false = line-based (mouse wheel).
    /// Populated for: scroll.
    pub precise: Option<bool>,

    /// Touch phase for scroll: "started", "moved", "ended".
    /// Populated for: scroll (trackpad gestures).
    pub touch_phase: Option<String>,

    /// The painted offset, in pixels from the start of the content.
    /// Populated for: scrollChange.
    pub scroll_x: Option<f64>,
    /// Populated for: scrollChange.
    pub scroll_y: Option<f64>,
    /// How far the X axis can scroll; 0 when it does not scroll.
    /// Populated for: scrollChange.
    pub max_scroll_x: Option<f64>,
    /// How far the Y axis can scroll. Populated for: scrollChange.
    pub max_scroll_y: Option<f64>,

    // ── Hover ────────────────────────────────────────────────────────
    /// true = mouse entered element, false = mouse left element.
    /// Populated for: mouseEnter, mouseLeave.
    pub hovered: Option<bool>,

    // ── Custom element payloads ──────────────────────────────────────
    /// Element-defined string payload.
    /// Populated for: `<diff>` toggleFile (the file path), showMore (the
    /// hidden line count), and lineClick (the line text); `<markdown>`
    /// linkClick (the URL); `<webview>` navigation requests (the URL).
    pub value: Option<String>,

    /// Stable ID for a pending `<webview>` navigation decision.
    pub navigation_id: Option<f64>,
    /// URL for a `<webview>` navigation request.
    pub navigation_url: Option<String>,
    /// Whether a navigation only changes the current document fragment and is
    /// therefore allowed immediately.
    pub is_same_document: Option<bool>,
    /// Whether the request targets a new window. Solo cancels these.
    pub is_new_window: Option<bool>,

    /// Line number on the pre-change side. Populated for: `<diff>` lineClick.
    pub old_line: Option<f64>,

    /// Line number on the post-change side. Populated for: `<diff>` lineClick.
    pub new_line: Option<f64>,

    // ── Virtual list and data grid ───────────────────────────────────
    /// First item index a data-driven `<virtual-list>` wants mounted, or the
    /// first row a `<data-grid>` needs. Populated for: rangeChange, needRows.
    pub range_start: Option<f64>,
    /// One past the last item index to mount, or one past the last row a
    /// `<data-grid>` needs. Populated for: rangeChange, needRows.
    pub range_end: Option<f64>,
    /// Item index of the row holding focus, which must stay mounted while it
    /// is out of range. Populated for: rangeChange, when a row has focus.
    pub focused_index: Option<f64>,

    // ── Data grid & layout ───────────────────────────────────────────
    /// The selected cell ranges, primary last. Populated for: `<data-grid>`
    /// selectionChange.
    pub cell_ranges: Option<Vec<CellRangePayload>>,
    /// The cell's row index. Populated for: `<data-grid>` cellContextMenu,
    /// cellDoubleClick.
    pub row: Option<f64>,
    /// The column index. Populated for: `<data-grid>` columnResize,
    /// cellContextMenu, cellDoubleClick.
    pub column: Option<f64>,
    /// The painted width in pixels. Populated for: `<data-grid>` columnResize,
    /// layout.
    pub width: Option<f64>,
    /// The painted height in pixels. Populated for: layout.
    pub height: Option<f64>,

    // ── File drop ────────────────────────────────────────────────────
    /// Absolute paths of the files and folders dropped from outside the app,
    /// in the order the platform reports them. Paths that are not valid
    /// UTF-8 are converted lossily. Populated for: fileDrop.
    pub paths: Option<Vec<String>>,

    // ── In-app drag and drop ─────────────────────────────────────────
    /// The dragged element's `dragData`, as JSON. Populated for: dragStart,
    /// dragOver, drop.
    pub data: Option<serde_json::Value>,

    // ── Open URLs ────────────────────────────────────────────────────
    /// URLs macOS asked the app to open: custom-scheme deep links and
    /// `file://` URLs, unvalidated. Populated for: openUrls (element 0).
    pub urls: Option<Vec<String>>,

    // ── Text editing ─────────────────────────────────────────────────
    /// The text's revision after the event. Populated for: `<input>` and
    /// `<textarea>` change and selectionChange.
    pub revision: Option<f64>,
    /// The edits that produced this revision, in the order they were applied;
    /// each one's offsets are in the text as the edits before it left it.
    /// Populated for: `<input>` and `<textarea>` change.
    pub edits: Option<Vec<TextEditPayload>>,
    /// What caused a change: "user", "undo", "redo", "api" or "value".
    /// Populated for: `<input>` and `<textarea>` change.
    pub origin: Option<String>,
    /// The selections, primary last. Populated for: selectionChange.
    pub selections: Option<Vec<TextSelectionPayload>>,
    /// Where the primary caret is drawn. Populated for: selectionChange.
    pub caret: Option<TextCaretPayload>,

    // ── Modifiers ────────────────────────────────────────────────────
    pub modifiers: Option<EventModifiers>,
}

/// A replacement of `start..end` with `text`. Offsets are UTF-16 code units.
#[derive(Debug, Clone, PartialEq)]
#[napi(object)]
pub struct TextEditPayload {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// A selection by UTF-16 offsets. `head` is where the caret is; it equals
/// `anchor` when nothing is selected.
#[derive(Debug, Clone, Copy, PartialEq)]
#[napi(object)]
pub struct TextSelectionPayload {
    pub anchor: f64,
    pub head: f64,
}

/// A rectangle of grid cells from `anchor` to `head`, both included. `head`
/// is the corner a shift-move moves.
#[derive(Debug, Clone, Copy, PartialEq)]
#[napi(object)]
pub struct CellRangePayload {
    pub anchor_row: f64,
    pub anchor_column: f64,
    pub head_row: f64,
    pub head_column: f64,
}

/// A caret's position and height in window coordinates (pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
#[napi(object)]
pub struct TextCaretPayload {
    pub x: f64,
    pub y: f64,
    pub height: f64,
}

impl Default for EventPayload {
    fn default() -> Self {
        Self {
            element_id: 0.0,
            event_type: String::new(),
            x: None,
            y: None,
            button: None,
            click_count: None,
            is_right_click: None,
            pressed_button: None,
            key: None,
            key_char: None,
            is_held: None,
            delta_x: None,
            delta_y: None,
            precise: None,
            touch_phase: None,
            scroll_x: None,
            scroll_y: None,
            max_scroll_x: None,
            max_scroll_y: None,
            hovered: None,
            value: None,
            navigation_id: None,
            navigation_url: None,
            is_same_document: None,
            is_new_window: None,
            old_line: None,
            new_line: None,
            range_start: None,
            range_end: None,
            focused_index: None,
            cell_ranges: None,
            row: None,
            column: None,
            width: None,
            height: None,
            paths: None,
            data: None,
            urls: None,
            revision: None,
            edits: None,
            origin: None,
            selections: None,
            caret: None,
            modifiers: None,
        }
    }
}

#[derive(Debug, Clone)]
#[napi(object)]
pub struct EventModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub cmd: bool,
}

impl Default for EventModifiers {
    fn default() -> Self {
        Self {
            shift: false,
            ctrl: false,
            alt: false,
            cmd: false,
        }
    }
}

/// Convert GPUI Modifiers → our napi EventModifiers.
impl From<gpui::Modifiers> for EventModifiers {
    fn from(m: gpui::Modifiers) -> Self {
        Self {
            shift: m.shift,
            ctrl: m.control,
            alt: m.alt,
            cmd: m.platform, // platform = Cmd on macOS, Win on Windows
        }
    }
}
