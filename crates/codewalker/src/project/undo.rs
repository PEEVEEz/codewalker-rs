//! Undo / redo (`UndoStep.cs`). CodeWalker records one step per widget drag or edit with the
//! start and end state of the item (`EntityPositionUndoStep`, `CarGenRotationUndoStep`, ...).
//! Here every step is a list of item changes with full before / after snapshots, which covers
//! the position / rotation / scale steps as well as panel field edits, adding, deleting and
//! pasting items, and whole-file operations.

use super::items::{ItemRef, ItemValue, get_item, insert_item, remove_item, set_item};
use super::model::{FileData, FileId, Project};

/// One change inside an undo step.
#[derive(Clone, Debug)]
pub enum Change {
    /// An item was modified.
    Set {
        /// The item.
        item: ItemRef,
        /// State before.
        before: ItemValue,
        /// State after.
        after: ItemValue,
    },
    /// An item was inserted at `item.index`.
    Insert {
        /// Where.
        item: ItemRef,
        /// The value.
        value: ItemValue,
    },
    /// An item was removed from `item.index`.
    Remove {
        /// Where.
        item: ItemRef,
        /// The removed value.
        value: ItemValue,
    },
    /// A whole file changed (used for operations with many side effects, like path node
    /// deletion with link fix-ups).
    File {
        /// The file.
        file: FileId,
        /// Contents before.
        before: Box<FileData>,
        /// Contents after.
        after: Box<FileData>,
    },
}

impl Change {
    /// The change that undoes this one.
    pub fn inverse(&self) -> Change {
        match self {
            Change::Set {
                item,
                before,
                after,
            } => Change::Set {
                item: *item,
                before: after.clone(),
                after: before.clone(),
            },
            Change::Insert { item, value } => Change::Remove {
                item: *item,
                value: value.clone(),
            },
            Change::Remove { item, value } => Change::Insert {
                item: *item,
                value: value.clone(),
            },
            Change::File {
                file,
                before,
                after,
            } => Change::File {
                file: *file,
                before: after.clone(),
                after: before.clone(),
            },
        }
    }

    fn item(&self) -> Option<ItemRef> {
        match self {
            Change::Set { item, .. } | Change::Insert { item, .. } => Some(*item),
            Change::Remove { .. } | Change::File { .. } => None,
        }
    }
}

/// An undoable step.
#[derive(Clone, Debug)]
pub struct UndoStep {
    /// Display name (`Entity: Position`, `Delete Entity`, ...).
    pub label: String,
    /// Changes in the order they were applied.
    pub changes: Vec<Change>,
    /// Coalescing key: consecutive edits with the same key merge into one step.
    pub merge_key: Option<String>,
    /// Time of the last merge (seconds, caller's clock).
    pub time: f64,
    /// The step of the world view's history this one belongs to (a widget drag, a clone): an undo
    /// or redo in one history pops the step of the same tag in the other.
    pub world: Option<u64>,
}

/// What an undo / redo touched, for re-selecting it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UndoResult {
    /// The item to select afterwards (none when it was deleted).
    pub select: Option<ItemRef>,
    /// The file that changed.
    pub file: Option<FileId>,
    /// The world tag of the step that was undone / redone.
    pub world: Option<u64>,
}

/// The undo and redo stacks.
#[derive(Clone, Debug, Default)]
pub struct UndoStack {
    undo: Vec<UndoStep>,
    redo: Vec<UndoStep>,
    /// Tag given to the steps pushed while it is set (see [`UndoStep::world`]).
    pub tag: Option<u64>,
}

/// Seconds within which edits with the same merge key coalesce.
pub const MERGE_WINDOW: f64 = 1.0;

/// Maximum number of steps kept.
pub const MAX_STEPS: usize = 500;

fn apply(p: &mut Project, c: &Change, forward: bool) -> Option<FileId> {
    match (c, forward) {
        (Change::Set { item, after, .. }, true) => {
            set_item(p, *item, after);
            Some(item.file)
        }
        (Change::Set { item, before, .. }, false) => {
            set_item(p, *item, before);
            Some(item.file)
        }
        (Change::Insert { item, value }, true) | (Change::Remove { item, value }, false) => {
            insert_item(p, *item, value);
            Some(item.file)
        }
        (Change::Insert { item, .. }, false) | (Change::Remove { item, .. }, true) => {
            remove_item(p, *item);
            Some(item.file)
        }
        (Change::File { file, after, .. }, true) => {
            let e = p.entry_mut(*file)?;
            e.data = (**after).clone();
            e.has_changed = true;
            Some(*file)
        }
        (Change::File { file, before, .. }, false) => {
            let e = p.entry_mut(*file)?;
            e.data = (**before).clone();
            e.has_changed = true;
            Some(*file)
        }
    }
}

impl UndoStack {
    /// Is there something to undo?
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Is there something to redo?
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Label of the next undo step.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    /// Labels of the whole redo stack, the next step to redo first.
    pub fn redo_labels(&self) -> Vec<String> {
        self.redo.iter().rev().map(|s| s.label.clone()).collect()
    }

    /// World tag of the next undo step.
    pub fn undo_tag(&self) -> Option<u64> {
        self.undo.last().and_then(|s| s.world)
    }

    /// World tag of the next redo step.
    pub fn redo_tag(&self) -> Option<u64> {
        self.redo.last().and_then(|s| s.world)
    }

    /// Label of the next redo step.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    /// Steps on the undo stack (oldest first).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn steps(&self) -> &[UndoStep] {
        &self.undo
    }

    /// Forget everything (closing a project).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Record an already applied step. Clears the redo stack. A step whose `merge_key` equals the
    /// top step's key and arrives within [`MERGE_WINDOW`] seconds is merged into it (keeping the
    /// top step's `before` states).
    pub fn push(&mut self, mut step: UndoStep) {
        if step.changes.is_empty() {
            return;
        }
        self.redo.clear();
        if step.world.is_none() {
            step.world = self.tag;
        }
        if let (Some(top), Some(key)) = (self.undo.last_mut(), &step.merge_key)
            && top.merge_key.as_ref() == Some(key)
            && step.time - top.time <= MERGE_WINDOW
            && merge_into(top, &step)
        {
            top.time = step.time;
            return;
        }
        self.undo.push(step);
        if self.undo.len() > MAX_STEPS {
            self.undo.remove(0);
        }
    }

    /// Record a single item edit (convenience for panels).
    pub fn push_set(
        &mut self,
        label: impl Into<String>,
        item: ItemRef,
        before: ItemValue,
        after: ItemValue,
        merge: bool,
        time: f64,
    ) {
        let label = label.into();
        self.push(UndoStep {
            merge_key: merge.then(|| format!("{label}|{item:?}")),
            label,
            changes: vec![Change::Set {
                item,
                before,
                after,
            }],
            time,
            world: None,
        });
    }

    /// Undo the last step.
    pub fn undo(&mut self, p: &mut Project) -> Option<UndoResult> {
        let step = self.undo.pop()?;
        let mut res = UndoResult::default();
        for c in step.changes.iter().rev() {
            res.file = apply(p, c, false).or(res.file);
            res.select = match c {
                Change::Set { item, .. } | Change::Remove { item, .. } => Some(*item),
                _ => None,
            };
        }
        res.world = step.world;
        self.redo.push(step);
        Some(res)
    }

    /// Redo the last undone step.
    pub fn redo(&mut self, p: &mut Project) -> Option<UndoResult> {
        let step = self.redo.pop()?;
        let mut res = UndoResult::default();
        for c in &step.changes {
            res.file = apply(p, c, true).or(res.file);
            res.select = c.item();
        }
        res.world = step.world;
        self.undo.push(step);
        Some(res)
    }
}

/// Merge `step` (single-item sets) into `top` by replacing the `after` states.
fn merge_into(top: &mut UndoStep, step: &UndoStep) -> bool {
    if top.changes.len() != step.changes.len() {
        return false;
    }
    for (a, b) in top.changes.iter().zip(&step.changes) {
        match (a, b) {
            (Change::Set { item: ia, .. }, Change::Set { item: ib, .. }) if ia == ib => {}
            _ => return false,
        }
    }
    for (a, b) in top.changes.iter_mut().zip(&step.changes) {
        if let (Change::Set { after, .. }, Change::Set { after: nb, .. }) = (a, b) {
            *after = nb.clone();
        }
    }
    true
}

/// Apply `changes` in order and record them as one step (the world view's undo / redo of a clone
/// runs the changes of the clone, or their inverses, so the project's own history stays valid).
/// Returns the files that changed.
pub fn do_changes(
    p: &mut Project,
    undo: &mut UndoStack,
    label: &str,
    changes: Vec<Change>,
) -> Vec<FileId> {
    let mut files = Vec::new();
    for c in &changes {
        if let Some(f) = apply(p, c, true)
            && !files.contains(&f)
        {
            files.push(f);
        }
    }
    for f in &files {
        p.set_changed(*f);
    }
    undo.push(UndoStep {
        label: label.to_string(),
        changes,
        merge_key: None,
        time: 0.0,
        world: None,
    });
    files
}

/// Apply an insert and record it.
pub fn do_insert(
    p: &mut Project,
    undo: &mut UndoStack,
    label: &str,
    item: ItemRef,
    value: ItemValue,
) -> Option<ItemRef> {
    let idx = insert_item(p, item, &value)?;
    let item = ItemRef { index: idx, ..item };
    undo.push(UndoStep {
        label: label.to_string(),
        changes: vec![Change::Insert { item, value }],
        merge_key: None,
        time: 0.0,
        world: None,
    });
    Some(item)
}

/// Apply a removal and record it.
pub fn do_remove(p: &mut Project, undo: &mut UndoStack, label: &str, item: ItemRef) -> bool {
    let Some(value) = remove_item(p, item) else {
        return false;
    };
    undo.push(UndoStep {
        label: label.to_string(),
        changes: vec![Change::Remove { item, value }],
        merge_key: None,
        time: 0.0,
        world: None,
    });
    true
}

/// Apply an edit and record it (no-op when the value is unchanged).
pub fn do_set(
    p: &mut Project,
    undo: &mut UndoStack,
    label: &str,
    item: ItemRef,
    value: ItemValue,
    time: f64,
    merge: bool,
) -> bool {
    let Some(before) = get_item(p, item) else {
        return false;
    };
    if format!("{before:?}") == format!("{value:?}") {
        return false;
    }
    if !set_item(p, item, &value) {
        return false;
    }
    undo.push_set(label, item, before, value, merge, time);
    true
}

/// Run a whole-file operation and record the file before / after.
pub fn do_file_op(
    p: &mut Project,
    undo: &mut UndoStack,
    label: &str,
    file: FileId,
    op: impl FnOnce(&mut FileData) -> bool,
) -> bool {
    let Some(e) = p.entry_mut(file) else {
        return false;
    };
    let before = e.data.clone();
    if !op(&mut e.data) {
        e.data = before;
        return false;
    }
    e.has_changed = true;
    let after = e.data.clone();
    undo.push(UndoStep {
        label: label.to_string(),
        changes: vec![Change::File {
            file,
            before: Box::new(before),
            after: Box::new(after),
        }],
        merge_key: None,
        time: 0.0,
        world: None,
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::cwproj::ProjectFileKind;
    use crate::project::items::{ItemKind, item_count, new_entity_def, ymap_entity};
    use glam::Vec3;
    use std::path::PathBuf;

    fn setup() -> (Project, FileId) {
        let mut p = Project::new();
        let id = p
            .add_entry(
                ProjectFileKind::Ymap,
                "map1.ymap".into(),
                PathBuf::new(),
                FileData::Ymap(Box::default()),
            )
            .unwrap();
        (p, id)
    }

    fn eref(file: FileId, index: usize) -> ItemRef {
        ItemRef {
            file,
            kind: ItemKind::Entity,
            index,
        }
    }

    fn pos(p: &Project, r: ItemRef) -> Vec3 {
        get_item(p, r).and_then(|v| v.position()).unwrap()
    }

    #[test]
    fn undo_redo_add_move_delete() {
        let (mut p, id) = setup();
        let mut u = UndoStack::default();
        let v = ItemValue::Entity(Box::new(ymap_entity(new_entity_def(Vec3::ZERO))));
        let r = do_insert(&mut p, &mut u, "New Entity", eref(id, 99), v).unwrap();
        assert_eq!(r.index, 0);
        // move (two drags merge into one step)
        for (t, x) in [(1.0, 1.0f32), (1.2, 2.0)] {
            let mut val = get_item(&p, r).unwrap();
            val.set_position(Vec3::new(x, 0.0, 0.0));
            assert!(do_set(&mut p, &mut u, "Entity: Position", r, val, t, true));
        }
        assert_eq!(u.steps().len(), 2);
        assert_eq!(pos(&p, r).x, 2.0);
        // a later edit outside the merge window is a new step
        let mut val = get_item(&p, r).unwrap();
        val.set_position(Vec3::new(5.0, 0.0, 0.0));
        do_set(&mut p, &mut u, "Entity: Position", r, val, 10.0, true);
        assert_eq!(u.steps().len(), 3);
        assert!(do_remove(&mut p, &mut u, "Delete Entity", r));
        assert_eq!(item_count(&p, id, ItemKind::Entity), 0);

        // undo delete
        let res = u.undo(&mut p).unwrap();
        assert_eq!(res.select, Some(r));
        assert_eq!(pos(&p, r).x, 5.0);
        // undo last move
        u.undo(&mut p);
        assert_eq!(pos(&p, r).x, 2.0);
        // undo merged move
        u.undo(&mut p);
        assert_eq!(pos(&p, r).x, 0.0);
        // undo add
        u.undo(&mut p);
        assert_eq!(item_count(&p, id, ItemKind::Entity), 0);
        assert!(!u.can_undo());

        // redo everything
        for _ in 0..4 {
            u.redo(&mut p).unwrap();
        }
        assert_eq!(item_count(&p, id, ItemKind::Entity), 0);
        u.undo(&mut p);
        assert_eq!(pos(&p, r).x, 5.0);
        // a new edit clears the redo stack
        let mut val = get_item(&p, r).unwrap();
        val.set_position(Vec3::ONE);
        do_set(&mut p, &mut u, "Entity: Position", r, val, 20.0, false);
        assert!(!u.can_redo());
    }

    #[test]
    fn unchanged_edit_is_not_recorded() {
        let (mut p, id) = setup();
        let mut u = UndoStack::default();
        let v = ItemValue::Entity(Box::new(ymap_entity(new_entity_def(Vec3::ZERO))));
        let r = do_insert(&mut p, &mut u, "New Entity", eref(id, 0), v).unwrap();
        let same = get_item(&p, r).unwrap();
        assert!(!do_set(&mut p, &mut u, "x", r, same, 0.0, false));
        assert_eq!(u.steps().len(), 1);
    }

    #[test]
    fn file_ops_undo() {
        let (mut p, id) = setup();
        let mut u = UndoStack::default();
        assert!(do_file_op(&mut p, &mut u, "Rename", id, |d| {
            d.ymap_mut().unwrap().name = "abc".into();
            true
        }));
        assert_eq!(p.entry(id).unwrap().data.ymap().unwrap().name, "abc");
        u.undo(&mut p);
        assert_eq!(p.entry(id).unwrap().data.ymap().unwrap().name, "");
        u.redo(&mut p);
        assert_eq!(p.entry(id).unwrap().data.ymap().unwrap().name, "abc");
    }
}
