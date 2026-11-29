//! In-app drag and drop between elements.
//!
//! A `draggable` element starts a GPUI drag of [`SoloDrag`] carrying its
//! `dragData` prop. The payload stays here, as a JSON value, while the drag
//! moves: only elements listening for `dragOver`/`dragLeave`/`drop` get
//! events, and GPUI applies the `dragOver` pseudo-style natively.
//!
//! Event order for one gesture:
//!
//! ```text
//! dragStart (source) → dragOver… / dragLeave (targets, per move)
//!   → drop (innermost target under the pointer, if any)
//!   → dragLeave (targets still under the pointer) → dragEnd (source)
//! ```
//!
//! `dragOver` fires on every pointer move over a listening element, so a
//! target can work out an insertion point from the position.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{px, Context, Div, Hsla, Pixels, Size, Stateful, Window};

use crate::element_tree::EventPayload;
use crate::renderer::{emit_event_full, EventCallback};
use crate::retained_tree::RetainedElement;
use crate::style::StyleDesc;

/// The value GPUI carries for a drag started inside the app.
pub(crate) struct SoloDrag {
    source: u64,
    data: Arc<serde_json::Value>,
}

thread_local! {
    /// The source element of the drag in progress, set when it starts.
    static ACTIVE_SOURCE: RefCell<Option<u64>> = const { RefCell::new(None) };
    /// Listening targets the pointer is over, so `dragLeave` fires once on the
    /// way out and once more when the drag ends over them.
    static INSIDE: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

/// Whether the element asked to be draggable.
pub(crate) fn is_draggable(element: &RetainedElement) -> bool {
    element.custom_props.get("draggable").and_then(|v| v.as_bool()) == Some(true)
}

fn listens(element: &RetainedElement, event: &str) -> bool {
    element.events.contains(event)
}

/// The floating preview under the pointer: a translucent copy of the source's
/// box (size, background, corner radius). It has no listeners, so it never
/// takes the hit test from the target under it.
struct DragPreview {
    size: Size<Pixels>,
    background: Hsla,
    radius: Pixels,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::div()
            .w(self.size.width)
            .h(self.size.height)
            .rounded(self.radius)
            .bg(self.background)
            .opacity(0.7)
    }
}

fn emit_with_data(
    callback: &Option<EventCallback>,
    id: u64,
    event_type: &str,
    position: gpui::Point<Pixels>,
    data: Option<&serde_json::Value>,
) {
    emit_event_full(callback, id, event_type, |p: &mut EventPayload| {
        p.x = Some(f64::from(f32::from(position.x)));
        p.y = Some(f64::from(f32::from(position.y)));
        p.data = data.cloned();
    });
}

/// Wire the drag source, drop target and `dragOver` style of one element.
pub(crate) fn wire(
    mut el: Stateful<Div>,
    element: &RetainedElement,
    style: Option<&StyleDesc>,
    callback: &Option<EventCallback>,
) -> Stateful<Div> {
    let id = element.id;

    if is_draggable(element) {
        let data = Arc::new(
            element
                .custom_props
                .get("dragData")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        );
        let background = style
            .and_then(|s| s.background_color.as_ref())
            .and_then(|c| c.hex())
            .map(|hex| gpui::rgba(hex).into())
            .filter(|c: &Hsla| c.a > 0.0)
            .unwrap_or(gpui::hsla(0.0, 0.0, 0.5, 0.5));
        let radius = px(style.and_then(|s| s.border_radius).unwrap_or(0.0) as f32);
        let start_callback = listens(element, "dragStart").then(|| callback.clone());
        el = el.on_drag(SoloDrag { source: id, data }, move |drag, _offset, window, cx| {
            ACTIVE_SOURCE.with(|s| *s.borrow_mut() = Some(drag.source));
            INSIDE.with(|s| s.borrow_mut().clear());
            if let Some(callback) = &start_callback {
                emit_with_data(callback, drag.source, "dragStart", window.mouse_position(), Some(&drag.data));
            }
            let size = crate::automation::get_bounds(drag.source)
                .map(|b| gpui::size(px(b.width as f32), px(b.height as f32)))
                .unwrap_or_else(|| gpui::size(px(0.0), px(0.0)));
            cx.new(|_| DragPreview { size, background, radius })
        });

        if listens(element, "dragEnd") {
            let callback = callback.clone();
            let end = Rc::new(move |event: &gpui::MouseUpEvent, cx: &mut gpui::App| {
                let is_source = ACTIVE_SOURCE.with(|s| *s.borrow() == Some(id));
                if is_source && cx.has_active_drag() {
                    ACTIVE_SOURCE.with(|s| s.borrow_mut().take());
                    let callback = callback.clone();
                    let position = event.position;
                    // After this mouse-up's dispatch, so it follows `drop`, and
                    // after the targets' deferred `dragLeave`, so it is last.
                    cx.defer(move |cx| {
                        cx.defer(move |_| emit_with_data(&callback, id, "dragEnd", position, None));
                    });
                }
            });
            // GPUI splits a capture-phase mouse up by whether the element is
            // hovered; together these see the release wherever it happens.
            let end_out = end.clone();
            el = el
                .capture_any_mouse_up(move |event, _window, cx| end(event, cx))
                .on_mouse_up_out(gpui::MouseButton::Left, move |event, _window, cx| end_out(event, cx));
        }
    }

    if listens(element, "drop") {
        let callback = callback.clone();
        el = el.on_drop(move |drag: &SoloDrag, window, _cx| {
            emit_with_data(&callback, id, "drop", window.mouse_position(), Some(&drag.data));
        });
    }

    let over = listens(element, "dragOver");
    let leave = listens(element, "dragLeave");
    if over || leave {
        let move_callback = callback.clone();
        el = el.on_drag_move(move |event: &gpui::DragMoveEvent<SoloDrag>, _window, cx| {
            let position = event.event.position;
            if event.bounds.contains(&position) {
                INSIDE.with(|s| s.borrow_mut().insert(id));
                if over {
                    let drag = event.drag(cx);
                    emit_with_data(&move_callback, id, "dragOver", position, Some(&drag.data));
                }
            } else if INSIDE.with(|s| s.borrow_mut().remove(&id)) && leave {
                emit_with_data(&move_callback, id, "dragLeave", position, None);
            }
        });
        let end_callback = callback.clone();
        let end = Rc::new(move |event: &gpui::MouseUpEvent, cx: &mut gpui::App| {
            if cx.has_active_drag() && INSIDE.with(|s| s.borrow_mut().remove(&id)) && leave {
                let callback = end_callback.clone();
                let position = event.position;
                cx.defer(move |_| emit_with_data(&callback, id, "dragLeave", position, None));
            }
        });
        let end_out = end.clone();
        el = el
            .capture_any_mouse_up(move |event, _window, cx| end(event, cx))
            .on_mouse_up_out(gpui::MouseButton::Left, move |event, _window, cx| end_out(event, cx));
    }

    if let Some(drag_style) = style.and_then(|s| s.drag_over.as_deref()) {
        let refinement = crate::renderer::apply_styles(gpui::StyleRefinement::default(), drag_style);
        el = el.drag_over::<SoloDrag>(move |_, _, _, _| refinement.clone());
    }

    el
}
