/// Retained element tree — the Rust-side source of truth for the UI.
///
/// Solid's universal renderer sends mutations (create, append, remove, etc.) via napi.
/// This tree stores those mutations. SoloView builds ephemeral GPUI elements
/// from it, while virtual lists defer offscreen subtrees until layout requests them.
///
/// All IDs are u64 — JS generates them with an incrementing counter,
/// passes them as numbers across napi (no string allocation).
use std::collections::{HashMap, HashSet};

use crate::style::StyleDesc;

pub struct RetainedElement {
    pub id: u64,
    pub element_type: String,
    pub style: Option<StyleDesc>,
    /// Shared so each frame's text run clones a pointer, not the string.
    pub content: Option<gpui::SharedString>,
    pub events: HashSet<String>,
    pub children: Vec<u64>,
    pub parent: Option<u64>,
    /// Props for custom elements (input, editor, diff, etc.).
    /// Keyed by prop name, values are JSON. Ignored for "div" and "text".
    pub custom_props: HashMap<String, serde_json::Value>,
    /// Take keyboard focus the first time this element gets a focus handle.
    /// Without it an `<input>` is dead until the user clicks it.
    pub auto_focus: bool,
    /// Last mutation applied to this element itself.
    pub revision: u64,
    /// Last mutation applied to this element or one of its descendants.
    pub subtree_revision: u64,
    /// Stable locator id from the Solid `testId` prop.
    pub test_id: Option<String>,
    /// Removed and destroyed by JS, but still painting its motion `exit`.
    /// The view destroys it when the exit ends (`finish_exit`).
    pub exiting: bool,
    /// Where `remove_child` took the element from, so a destroy can put it
    /// back there to play its exit. Cleared when it is inserted again.
    removed_from: Option<RemovedFrom>,
}

#[derive(Clone, Copy)]
struct RemovedFrom {
    parent: u64,
    index: usize,
    /// The sibling after it, a steadier anchor than `index` when other
    /// children move.
    next: Option<u64>,
}

impl RetainedElement {
    pub fn new(id: u64, element_type: String, revision: u64) -> Self {
        Self {
            id,
            element_type,
            style: None,
            content: None,
            events: HashSet::new(),
            children: Vec::new(),
            parent: None,
            auto_focus: false,
            revision,
            subtree_revision: revision,
            test_id: None,
            custom_props: HashMap::new(),
            exiting: false,
            removed_from: None,
        }
    }
}

/// Remove `id` from a child list. Searches from the end, where Solid's
/// appends and keyed moves usually land.
fn remove_id(children: &mut Vec<u64>, id: u64) {
    if let Some(index) = children.iter().rposition(|child| *child == id) {
        children.remove(index);
    }
}

/// Windows whose painted subtree changed since the last
/// `take_dirty_windows`: the main window and `openWindow` roots.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DirtyWindows {
    pub main: bool,
    pub roots: Vec<u64>,
}

impl DirtyWindows {
    pub fn is_empty(&self) -> bool {
        !self.main && self.roots.is_empty()
    }

    fn add_root(&mut self, root: u64) {
        if !self.roots.contains(&root) {
            self.roots.push(root);
        }
    }

    /// Coalesces invalidations queued for the macOS main thread.
    #[cfg(target_os = "macos")]
    pub fn merge(&mut self, other: DirtyWindows) {
        self.main |= other.main;
        for root in other.roots {
            self.add_root(root);
        }
    }
}

pub struct RetainedTree {
    pub elements: HashMap<u64, RetainedElement>,
    /// The root element ID set by appendChildToContainer.
    pub root_id: Option<u64>,
    /// Roots of the windows opened with `openWindow`, in opening order. Each
    /// is a parentless subtree beside `root_id`, painted by its own window.
    pub window_roots: Vec<u64>,
    next_revision: u64,
    /// Bumped by every change that can alter what a frame builds, so per-frame
    /// bookkeeping can skip work when nothing changed.
    generation: u64,
    dirty: DirtyWindows,
}

impl RetainedTree {
    pub fn new() -> Self {
        Self {
            elements: HashMap::new(),
            root_id: None,
            window_roots: Vec::new(),
            next_revision: 1,
            generation: 0,
            dirty: DirtyWindows::default(),
        }
    }

    /// See `generation`. Compare two reads to tell whether the tree changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn set_root(&mut self, id: u64) {
        self.root_id = Some(id);
        self.generation += 1;
        self.dirty.main = true;
    }

    /// The windows to repaint for the changes since the last call.
    pub fn take_dirty_windows(&mut self) -> DirtyWindows {
        std::mem::take(&mut self.dirty)
    }

    /// Every window, for a repaint that does not come from a tree change.
    pub fn all_windows(&self) -> DirtyWindows {
        DirtyWindows {
            main: true,
            roots: self.window_roots.clone(),
        }
    }

    /// Mark the window that paints `top`, a parentless element, as dirty.
    /// Detached subtrees paint nowhere.
    fn mark_window_dirty(&mut self, top: u64) {
        if self.root_id == Some(top) {
            self.dirty.main = true;
        } else if self.window_roots.contains(&top) {
            self.dirty.add_root(top);
        }
    }

    fn top_ancestor(&self, id: u64) -> u64 {
        let mut current = id;
        while let Some(parent) = self.elements.get(&current).and_then(|e| e.parent) {
            current = parent;
        }
        current
    }

    /// The window root `id` is painted under, or None for the main window
    /// (including elements that are not attached to any window yet).
    pub fn window_root_of(&self, id: u64) -> Option<u64> {
        let mut current = id;
        while let Some(parent) = self.elements.get(&current).and_then(|e| e.parent) {
            current = parent;
        }
        self.window_roots.contains(&current).then_some(current)
    }

    /// List `root` as a window root. It must exist, have no parent, and not
    /// already be the main root or another window's root.
    pub fn add_window_root(&mut self, root: u64) -> Result<(), String> {
        let element = self
            .elements
            .get(&root)
            .ok_or_else(|| format!("Window root element {root} does not exist"))?;
        if element.parent.is_some() {
            return Err(format!("Window root element {root} must not have a parent"));
        }
        if self.root_id == Some(root) || self.window_roots.contains(&root) {
            return Err(format!("Element {root} is already a window root"));
        }
        self.window_roots.push(root);
        self.generation += 1;
        self.dirty.add_root(root);
        Ok(())
    }

    /// `id` and every descendant.
    pub fn subtree_ids(&self, id: u64) -> Vec<u64> {
        let mut ids = Vec::new();
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            if let Some(element) = self.elements.get(&current) {
                ids.push(current);
                stack.extend(element.children.iter().copied());
            }
        }
        ids
    }

    pub fn create_element(&mut self, id: u64, element_type: String) {
        let revision = self.take_revision();
        self.elements
            .insert(id, RetainedElement::new(id, element_type, revision));
    }

    fn take_revision(&mut self) -> u64 {
        self.generation += 1;
        let revision = self.next_revision;
        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        revision
    }

    fn mark_changed(&mut self, id: u64) {
        let revision = self.take_revision();
        if let Some(element) = self.elements.get_mut(&id) {
            element.revision = revision;
        }
        let mut current = Some(id);
        let mut top = None;
        while let Some(current_id) = current {
            let Some(element) = self.elements.get_mut(&current_id) else {
                break;
            };
            element.subtree_revision = revision;
            top = Some(current_id);
            current = element.parent;
        }
        if let Some(top) = top {
            self.mark_window_dirty(top);
        }
    }

    /// Recursively destroy an element and all its children.
    /// Returns all destroyed IDs so the caller can clean up JS-side state.
    ///
    /// An element removed from a `div` whose `motion` has an `exit` is put
    /// back where it was instead, inert, to play the exit; its IDs are still
    /// returned, since JS is done with them.
    pub fn destroy_element(&mut self, id: u64) -> Vec<u64> {
        if let Some(ids) = self.begin_exit(id) {
            return ids;
        }
        let mut destroyed = Vec::new();
        self.generation += 1;
        let top = self.top_ancestor(id);
        self.mark_window_dirty(top);
        self.destroy_element_recursive(id, &mut destroyed);
        #[cfg(target_os = "macos")]
        crate::context_menu::cancel_destroyed(&destroyed);
        #[cfg(all(not(target_os = "macos"), ui_thread))]
        crate::context_menu_gpui::cancel_destroyed(&destroyed);
        if self.root_id == Some(id) {
            self.root_id = None;
        }
        self.window_roots.retain(|root| *root != id);
        destroyed
    }

    /// Put a removed element with a motion `exit` back in its old place as an
    /// exiting element. None when it does not qualify for an exit.
    fn begin_exit(&mut self, id: u64) -> Option<Vec<u64>> {
        let element = self.elements.get(&id)?;
        let from = element.removed_from?;
        let has_exit = element
            .custom_props
            .get("motion")
            .and_then(|motion| motion.get("exit"))
            .is_some_and(|exit| !exit.is_null());
        if element.parent.is_some() || element.exiting || !has_exit {
            return None;
        }
        // Virtual lists and custom elements map children to their own rows
        // and slots; only a plain container can hold an extra child.
        let parent = self.elements.get_mut(&from.parent).filter(|p| p.element_type == "div")?;
        let index = from
            .next
            .and_then(|next| parent.children.iter().position(|child| *child == next))
            .unwrap_or(from.index.min(parent.children.len()));
        parent.children.insert(index, id);

        let ids = self.subtree_ids(id);
        for child in &ids {
            if let Some(element) = self.elements.get_mut(child) {
                // Inert: no listeners, no focus, no drag.
                element.events.clear();
                element.auto_focus = false;
                for key in ["tabIndex", "trapFocus", "draggable"] {
                    element.custom_props.remove(key);
                }
            }
        }
        if let Some(element) = self.elements.get_mut(&id) {
            element.parent = Some(from.parent);
            element.exiting = true;
            element.removed_from = None;
        }
        self.mark_changed(id);
        #[cfg(target_os = "macos")]
        crate::context_menu::cancel_destroyed(&ids);
        #[cfg(all(not(target_os = "macos"), ui_thread))]
        crate::context_menu_gpui::cancel_destroyed(&ids);
        Some(ids)
    }

    /// Destroy an exiting element whose exit has ended. Returns whether it
    /// was still there to destroy.
    pub fn finish_exit(&mut self, id: u64) -> bool {
        if !self.elements.get(&id).is_some_and(|e| e.exiting) {
            return false;
        }
        if let Some(parent) = self.detach(id) {
            self.mark_changed(parent);
        }
        if let Some(element) = self.elements.get_mut(&id) {
            element.parent = None;
        }
        self.destroy_element(id);
        true
    }

    fn destroy_element_recursive(&mut self, id: u64, destroyed: &mut Vec<u64>) {
        if let Some(element) = self.elements.remove(&id) {
            destroyed.push(id);
            for child_id in element.children {
                self.destroy_element_recursive(child_id, destroyed);
            }
        }
    }

    pub fn append_child(&mut self, parent_id: u64, child_id: u64) {
        // Remove from old parent if any
        let old_parent_id = self.detach(child_id);
        // Set new parent
        if let Some(child) = self.elements.get_mut(&child_id) {
            child.parent = Some(parent_id);
            child.removed_from = None;
        }
        // Add to new parent's children
        if let Some(parent) = self.elements.get_mut(&parent_id) {
            parent.children.push(child_id);
        }
        if let Some(old_parent_id) = old_parent_id {
            self.mark_changed(old_parent_id);
        }
        self.mark_changed(parent_id);
    }

    pub fn remove_child(&mut self, parent_id: u64, child_id: u64) {
        let mut removed_from = None;
        if let Some(parent) = self.elements.get_mut(&parent_id) {
            if let Some(index) = parent.children.iter().rposition(|child| *child == child_id) {
                parent.children.remove(index);
                removed_from = Some(RemovedFrom {
                    parent: parent_id,
                    index,
                    next: parent.children.get(index).copied(),
                });
            }
        }
        if let Some(child) = self.elements.get_mut(&child_id) {
            child.parent = None;
            child.removed_from = removed_from;
        }
        self.mark_changed(parent_id);
    }

    /// Take `child_id` out of its parent's children and return that parent.
    fn detach(&mut self, child_id: u64) -> Option<u64> {
        let old_parent_id = self.elements.get(&child_id).and_then(|e| e.parent)?;
        if let Some(old_parent) = self.elements.get_mut(&old_parent_id) {
            remove_id(&mut old_parent.children, child_id);
        }
        Some(old_parent_id)
    }

    pub fn insert_before(&mut self, parent_id: u64, child_id: u64, before_id: u64) {
        // Remove from old parent if any
        let old_parent_id = self.detach(child_id);
        // Set new parent
        if let Some(child) = self.elements.get_mut(&child_id) {
            child.parent = Some(parent_id);
            child.removed_from = None;
        }
        // Insert before the target
        if let Some(parent) = self.elements.get_mut(&parent_id) {
            let pos = parent
                .children
                .iter()
                .rposition(|c| *c == before_id)
                .unwrap_or(parent.children.len());
            parent.children.insert(pos, child_id);
        }
        if let Some(old_parent_id) = old_parent_id {
            self.mark_changed(old_parent_id);
        }
        self.mark_changed(parent_id);
    }

    pub fn set_style(&mut self, id: u64, style: StyleDesc) {
        let mut changed = false;
        if let Some(element) = self.elements.get_mut(&id) {
            if element.style.as_ref() != Some(&style) {
                element.style = Some(style);
                changed = true;
            }
        }
        if changed {
            self.mark_changed(id);
        }
    }

    pub fn set_text(&mut self, id: u64, content: String) {
        let mut changed = false;
        if let Some(element) = self.elements.get_mut(&id) {
            if element.content.as_deref() != Some(content.as_str()) {
                element.content = Some(content.into());
                changed = true;
            }
        }
        if changed {
            self.mark_changed(id);
        }
    }

    pub fn set_event_listener(&mut self, id: u64, event_type: String, has_handler: bool) {
        let Some(element) = self.elements.get_mut(&id) else {
            return;
        };
        let changed = if has_handler {
            element.events.insert(event_type)
        } else {
            element.events.remove(&event_type)
        };
        // Listeners change the built element (and its focus handle).
        if changed {
            self.mark_changed(id);
        }
    }

    /// Set a custom prop on an element (for non-div/text elements).
    pub fn set_custom_prop(&mut self, id: u64, key: String, value: serde_json::Value) {
        // `autoFocus` changes focus bookkeeping without changing the element.
        self.generation += 1;
        let mut changed = false;
        if let Some(element) = self.elements.get_mut(&id) {
            // `autoFocus` applies to every element type, so it is lifted out of
            // the custom-prop map that only custom elements read.
            if key == "autoFocus" {
                element.auto_focus = value.as_bool().unwrap_or(false);
                return;
            }
            if key == "testId" {
                element.test_id = value.as_str().map(str::to_string);
                return;
            }
            if value.is_null() {
                changed = element.custom_props.remove(&key).is_some();
            } else {
                if element.custom_props.get(&key) != Some(&value) {
                    element.custom_props.insert(key, value);
                    changed = true;
                }
            }
        }
        if changed {
            self.mark_changed(id);
        }
    }

    /// Read a custom prop value from an element.
    pub fn get_custom_prop(&self, id: u64, key: &str) -> Option<&serde_json::Value> {
        self.elements.get(&id)?.custom_props.get(key)
    }

    #[cfg(feature = "automation")]
    pub fn to_json(
        &self,
        bounds: &std::collections::HashMap<u64, crate::automation::ElementBounds>,
    ) -> serde_json::Value {
        match self.root_id {
            Some(root_id) => element_to_json(root_id, self, bounds),
            None => serde_json::Value::Null,
        }
    }

    /// The trees of the windows opened with `openWindow`, in opening order.
    #[cfg(feature = "automation")]
    pub fn windows_to_json(
        &self,
        bounds: &std::collections::HashMap<u64, crate::automation::ElementBounds>,
    ) -> serde_json::Value {
        serde_json::Value::Array(
            self.window_roots
                .iter()
                .map(|&root| element_to_json(root, self, bounds))
                .collect(),
        )
    }
}

#[cfg(feature = "automation")]
fn element_to_json(
    id: u64,
    tree: &RetainedTree,
    bounds: &std::collections::HashMap<u64, crate::automation::ElementBounds>,
) -> serde_json::Value {
    let Some(element) = tree.elements.get(&id) else {
        return serde_json::Value::Null;
    };

    let mut obj = serde_json::Map::new();
    obj.insert(
        "type".to_string(),
        serde_json::Value::String(element.element_type.clone()),
    );
    obj.insert("id".to_string(), serde_json::json!(element.id));

    if let Some(ref test_id) = element.test_id {
        obj.insert(
            "testId".to_string(),
            serde_json::Value::String(test_id.clone()),
        );
    }

    if let Some(ref content) = element.content {
        obj.insert(
            "text".to_string(),
            serde_json::Value::String(content.to_string()),
        );
    }

    if let Some(rect) = bounds.get(&id) {
        obj.insert(
            "bounds".to_string(),
            serde_json::json!({
                "x": rect.x,
                "y": rect.y,
                "width": rect.width,
                "height": rect.height,
            }),
        );
    }

    if let Some(ref style) = element.style {
        if let Ok(style_json) = serde_json::to_value(style) {
            if let serde_json::Value::Object(ref map) = style_json {
                let filtered: serde_json::Map<String, serde_json::Value> = map
                    .iter()
                    .filter(|(_, v)| !v.is_null())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                if !filtered.is_empty() {
                    obj.insert("style".to_string(), serde_json::Value::Object(filtered));
                }
            }
        }
    }

    if !element.events.is_empty() {
        let mut events: Vec<String> = element.events.iter().cloned().collect();
        events.sort();
        obj.insert("events".to_string(), serde_json::json!(events));
    }

    if !element.custom_props.is_empty() {
        let custom: serde_json::Map<String, serde_json::Value> = element
            .custom_props
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        obj.insert("customProps".to_string(), serde_json::Value::Object(custom));
    }

    if !element.children.is_empty() {
        let children: Vec<serde_json::Value> = element
            .children
            .iter()
            .map(|&cid| element_to_json(cid, tree, bounds))
            .filter(|v| !v.is_null())
            .collect();
        if !children.is_empty() {
            obj.insert("children".to_string(), serde_json::Value::Array(children));
        }
    }

    serde_json::Value::Object(obj)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_resolve_to_the_window_root_they_are_attached_under() {
        let mut tree = RetainedTree::new();
        for id in 1..=5 {
            tree.create_element(id, "div".into());
        }
        tree.root_id = Some(1);
        tree.append_child(1, 2);
        tree.window_roots.push(3);
        tree.append_child(3, 4);

        assert_eq!(tree.window_root_of(2), None);
        assert_eq!(tree.window_root_of(4), Some(3));
        assert_eq!(tree.window_root_of(3), Some(3));
        // Detached elements belong to no secondary window.
        assert_eq!(tree.window_root_of(5), None);

        let mut subtree = tree.subtree_ids(3);
        subtree.sort();
        assert_eq!(subtree, vec![3, 4]);

        tree.destroy_element(3);
        assert!(tree.window_roots.is_empty());
    }

    #[test]
    fn only_parentless_elements_become_window_roots() {
        let mut tree = RetainedTree::new();
        for id in 1..=3 {
            tree.create_element(id, "div".into());
        }
        tree.root_id = Some(1);
        tree.append_child(1, 2);

        assert!(tree.add_window_root(1).is_err());
        assert!(tree.add_window_root(2).is_err());
        assert!(tree.add_window_root(9).is_err());
        assert!(tree.add_window_root(3).is_ok());
        assert!(tree.add_window_root(3).is_err());
        assert_eq!(tree.window_roots, vec![3]);
    }

    /// A root div 1 with rows 2, 3, 4; row 3 has a child 5 and an exit.
    fn list_with_exit() -> RetainedTree {
        let mut tree = RetainedTree::new();
        for id in 1..=5 {
            tree.create_element(id, "div".into());
        }
        tree.set_root(1);
        for id in 2..=4 {
            tree.append_child(1, id);
        }
        tree.append_child(3, 5);
        tree.set_custom_prop(
            3,
            "motion".into(),
            serde_json::json!({ "animate": { "opacity": 1 }, "exit": { "opacity": 0 } }),
        );
        tree.set_custom_prop(3, "tabIndex".into(), serde_json::json!(0));
        tree.set_event_listener(5, "click".into(), true);
        tree
    }

    #[test]
    fn a_removed_element_with_an_exit_stays_in_place_until_its_exit_ends() {
        let mut tree = list_with_exit();
        tree.remove_child(1, 3);
        let mut destroyed = tree.destroy_element(3);
        destroyed.sort();

        // JS gets the IDs back; the tree keeps the subtree, inert, in place.
        assert_eq!(destroyed, vec![3, 5]);
        assert_eq!(tree.elements[&1].children, vec![2, 3, 4]);
        assert!(tree.elements[&3].exiting);
        assert_eq!(tree.elements[&3].parent, Some(1));
        assert!(tree.get_custom_prop(3, "tabIndex").is_none());
        assert!(tree.elements[&5].events.is_empty());

        assert!(tree.finish_exit(3));
        assert_eq!(tree.elements[&1].children, vec![2, 4]);
        assert!(!tree.elements.contains_key(&3));
        assert!(!tree.elements.contains_key(&5));
        assert!(!tree.finish_exit(3));
    }

    #[test]
    fn an_exit_goes_back_before_the_sibling_that_followed_it() {
        let mut tree = list_with_exit();
        tree.remove_child(1, 3);
        // Same batch: row 2 moves to the end.
        tree.append_child(1, 2);
        tree.destroy_element(3);
        assert_eq!(tree.elements[&1].children, vec![3, 4, 2]);
    }

    #[test]
    fn a_moved_or_unqualified_element_is_destroyed_at_once() {
        // Removed and re-inserted in the same batch: a keyed move, no exit.
        let mut tree = list_with_exit();
        tree.remove_child(1, 3);
        tree.insert_before(1, 3, 2);
        assert!(tree.elements[&3].removed_from.is_none());
        assert_eq!(tree.elements[&1].children, vec![3, 2, 4]);

        // Destroyed without having been removed from a parent.
        let mut tree = list_with_exit();
        tree.detach(3);
        tree.elements.get_mut(&3).unwrap().parent = None;
        tree.destroy_element(3);
        assert!(!tree.elements.contains_key(&3));

        // A parent that maps its children itself cannot hold an extra one.
        let mut tree = list_with_exit();
        tree.elements.get_mut(&1).unwrap().element_type = "virtual-list".into();
        tree.remove_child(1, 3);
        tree.destroy_element(3);
        assert!(!tree.elements.contains_key(&3));
        assert_eq!(tree.elements[&1].children, vec![2, 4]);

        // No exit in the motion.
        let mut tree = list_with_exit();
        tree.set_custom_prop(3, "motion".into(), serde_json::json!({ "animate": { "opacity": 1 } }));
        tree.remove_child(1, 3);
        tree.destroy_element(3);
        assert!(!tree.elements.contains_key(&3));
    }
}
