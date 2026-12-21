//! 單一 Document（§2.3、§3.4～§3.6、§4.4、§6.1）：樹 + 歷史 + 選取，所有改樹的動作都在這裡。

use std::collections::HashMap;
use std::path::PathBuf;

use crate::history::{History, MoveRec, Step};
use crate::tree::{NameError, NodeId, ROOT, Subtree, Tree, Uid, validate_name};

pub const ROOT_NAME: &str = "Root";
pub const UNTITLED: &str = "未命名";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditAction {
    Insert,
    CreateChild,
    Rename,
    Paste,
    Delete,
    Move,
    Group,
    CancelGroup,
    Undo,
    Redo,
}

/// 樹被改了的通知內容。
#[derive(Clone, Debug)]
pub struct TreeEdited {
    pub action: EditAction,
    pub nodes: Vec<NodeId>,
}

pub struct Document {
    tree: Tree,
    history: History,
    selection: Option<NodeId>,
    /// 每個父節點（含 ROOT）上次選過的子節點。
    last_child: HashMap<NodeId, NodeId>,
    pub file_path: Option<PathBuf>,
    pub display_name: String,
    pub csv_source: Option<PathBuf>,
    pub dirty: bool,
}

impl Document {
    /// 新文件：只有一個選取中的 `Root`（§10.4）。
    pub fn new_blank() -> Self {
        Self::from_tree(Tree::new(), None, UNTITLED.into(), None)
    }

    /// 載入樹。樹是空的時補一個 `Root` 並選取它（§10.5 第 4～5 步）。
    pub fn from_tree(
        mut tree: Tree,
        file_path: Option<PathBuf>,
        display_name: String,
        csv_source: Option<PathBuf>,
    ) -> Self {
        let mut selection = None;
        if tree.is_empty() {
            let root = tree.new_node(ROOT_NAME.into(), Uid::random());
            tree.attach_at(ROOT, 0, root);
            selection = Some(root);
        }
        let mut doc = Document {
            tree,
            history: History::default(),
            selection: None,
            last_child: HashMap::new(),
            file_path,
            display_name,
            csv_source,
            dirty: false,
        };
        doc.select(selection);
        doc
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn selection(&self) -> Option<NodeId> {
        self.selection.filter(|&n| self.tree.contains(n))
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// 選取節點並沿路徑記下每一層的「上次的子節點」。
    pub fn select(&mut self, node: Option<NodeId>) {
        let node = node.filter(|&n| self.tree.contains(n));
        self.selection = node;
        if let Some(n) = node {
            let mut child = n;
            while let Some(p) = self.tree.parent(child) {
                self.last_child.insert(p, child);
                child = p;
            }
        }
    }

    /// `last_child[parent]`，已經不是子節點時丟掉這筆記錄。
    pub fn last_child_of(&mut self, parent: NodeId) -> Option<NodeId> {
        let c = *self.last_child.get(&parent)?;
        if self.tree.parent(c) == Some(parent) && (parent == ROOT || self.tree.contains(parent)) {
            Some(c)
        } else {
            self.last_child.remove(&parent);
            None
        }
    }

    fn edited(
        &mut self,
        action: EditAction,
        nodes: Vec<NodeId>,
        select: Option<NodeId>,
    ) -> TreeEdited {
        self.select(select);
        self.dirty = true;
        TreeEdited { action, nodes }
    }

    fn parent_ok(&self, parent: NodeId) -> bool {
        parent == ROOT || self.tree.contains(parent)
    }

    // ---- 編輯動作 ----

    pub fn insert(&mut self, parent: NodeId, position: usize, name: &str) -> Option<TreeEdited> {
        if !self.parent_ok(parent) {
            return None;
        }
        let name = validate_name(name).ok()?;
        let name = self.tree.unique_child_name(parent, &name);
        let id = self.tree.new_node(name, Uid::random());
        let pos = position.min(self.tree.children(parent).len());
        self.tree.attach_at(parent, pos, id);
        self.history.record(Step::Structure {
            parent,
            items: vec![(pos, id)],
            inserted: true,
        });
        Some(self.edited(EditAction::Insert, vec![id], Some(id)))
    }

    pub fn create_child(&mut self, leaf: NodeId, name: &str) -> Option<TreeEdited> {
        if !self.tree.contains(leaf) || self.tree.has_children(leaf) {
            return None;
        }
        let mut e = self.insert(leaf, 0, name)?;
        e.action = EditAction::CreateChild;
        Some(e)
    }

    pub fn rename(&mut self, node: NodeId, name: &str) -> Option<TreeEdited> {
        if !self.tree.contains(node) {
            return None;
        }
        let name = validate_name(name).ok()?;
        if name == self.tree.name(node) {
            return None;
        }
        let parent = self.tree.parent(node)?;
        let new = self.tree.unique_child_name(parent, &name);
        let old = self.tree.name(node).to_string();
        self.tree.rename(node, new.clone());
        self.history.record(Step::Rename { node, old, new });
        Some(self.edited(EditAction::Rename, vec![node], Some(node)))
    }

    /// 依序把每個來源的複本插在 `position`、`position+1`…；回傳 uid 對照。
    pub fn paste(
        &mut self,
        parent: NodeId,
        position: usize,
        sources: &[Subtree],
        primary: Option<Uid>,
    ) -> Option<(TreeEdited, Vec<(Uid, Uid)>)> {
        if !self.parent_ok(parent) || sources.is_empty() {
            return None;
        }
        let start = position.min(self.tree.children(parent).len());
        let mut items = Vec::new();
        let mut map = Vec::new();
        for (i, s) in sources.iter().enumerate() {
            let name = self.tree.unique_child_name(parent, &s.name);
            let (id, m) = self.tree.insert_copy_at(parent, start + i, s, name);
            items.push((start + i, id));
            map.extend(m);
        }
        let nodes: Vec<NodeId> = items.iter().map(|&(_, n)| n).collect();
        let focus = primary
            .and_then(|p| map.iter().find(|(src, _)| *src == p).map(|&(_, copy)| copy))
            .and_then(|copy| {
                nodes
                    .iter()
                    .flat_map(|&n| std::iter::once(n).chain(self.tree.descendants(n)))
                    .find(|&n| self.tree.uid(n) == Some(copy))
            })
            .or(nodes.first().copied());
        self.history.record(Step::Structure {
            parent,
            items,
            inserted: true,
        });
        Some((self.edited(EditAction::Paste, nodes, focus), map))
    }

    pub fn delete(&mut self, nodes: &[NodeId]) -> Option<TreeEdited> {
        let tops = self.tree.top_level(nodes);
        let first_parent = self.tree.parent(*tops.first()?)?;
        // 依父節點分組，記下移除前的位置。
        let mut groups: Vec<(NodeId, Vec<(usize, NodeId)>)> = Vec::new();
        for &n in &tops {
            let p = self.tree.parent(n)?;
            let pos = self.tree.sibling_number(n) - 1;
            match groups.iter_mut().find(|(gp, _)| *gp == p) {
                Some((_, items)) => items.push((pos, n)),
                None => groups.push((p, vec![(pos, n)])),
            }
        }
        self.history.begin();
        for (parent, items) in &mut groups {
            items.sort_by_key(|&(pos, _)| pos);
            for &(_, n) in items.iter() {
                self.tree.detach(n);
            }
            self.history.record(Step::Structure {
                parent: *parent,
                items: items.clone(),
                inserted: false,
            });
        }
        let min_pos = groups
            .iter()
            .find(|(p, _)| *p == first_parent)
            .map_or(0, |(_, items)| items[0].0);
        let siblings = self.tree.children(first_parent);
        let mut select = if let Some(&s) = siblings.get(min_pos).or(siblings.last()) {
            Some(s)
        } else if first_parent == ROOT {
            None
        } else {
            Some(first_parent)
        };
        // 刪光補根：和刪除本身同一步。
        if self.tree.is_empty() {
            let root = self.tree.new_node(ROOT_NAME.into(), Uid::random());
            self.tree.attach_at(ROOT, 0, root);
            self.history.record(Step::Structure {
                parent: ROOT,
                items: vec![(0, root)],
                inserted: true,
            });
            select = Some(root);
        }
        self.history.end();
        Some(self.edited(EditAction::Delete, tops, select))
    }

    /// §3.5 的 No-op 判斷與調整後的插入位置；不合法時回傳 None。
    pub fn move_target(
        &self,
        nodes: &[NodeId],
        parent: NodeId,
        position: usize,
    ) -> Option<(Vec<NodeId>, usize, bool)> {
        if !self.parent_ok(parent) || nodes.iter().any(|&n| !self.tree.contains(n)) {
            return None;
        }
        let tops = self.tree.top_level(nodes);
        if tops.is_empty()
            || tops
                .iter()
                .any(|&t| t == parent || self.tree.is_descendant_of(parent, t))
        {
            return None;
        }
        let clamped = position.min(self.tree.children(parent).len());
        let before = tops
            .iter()
            .filter(|&&t| {
                self.tree.parent(t) == Some(parent) && self.tree.sibling_number(t) - 1 < clamped
            })
            .count();
        let insert_at = clamped - before;
        let noop = tops.iter().enumerate().all(|(i, &t)| {
            self.tree.parent(t) == Some(parent) && self.tree.sibling_number(t) - 1 == insert_at + i
        });
        Some((tops, insert_at, noop))
    }

    pub fn move_nodes(
        &mut self,
        nodes: &[NodeId],
        parent: NodeId,
        position: usize,
        primary: Option<NodeId>,
    ) -> Option<TreeEdited> {
        let (tops, insert_at, noop) = self.move_target(nodes, parent, position)?;
        if noop {
            return None;
        }
        let mut recs: Vec<MoveRec> = tops
            .iter()
            .map(|&n| MoveRec {
                node: n,
                from_parent: self.tree.parent(n).unwrap_or(ROOT),
                from_index: self.tree.sibling_number(n) - 1,
                from_name: self.tree.name(n).to_string(),
                to_parent: parent,
                to_index: 0,
                to_name: String::new(),
            })
            .collect();
        for r in &recs {
            self.tree.detach(r.node);
        }
        for (i, r) in recs.iter_mut().enumerate() {
            let name = self.tree.unique_child_name(parent, &r.from_name);
            self.tree.rename_detached(r.node, name.clone());
            self.tree.attach_at(parent, insert_at + i, r.node);
            r.to_index = insert_at + i;
            r.to_name = name;
        }
        self.history.record(Step::Move(recs));
        let select = primary
            .filter(|&p| self.tree.contains(p))
            .or(tops.first().copied());
        Some(self.edited(EditAction::Move, tops, select))
    }

    /// 群組（§3.6）。名稱不合法時丟錯誤，樹不動。
    pub fn group(&mut self, nodes: &[NodeId], name: &str) -> Result<Option<TreeEdited>, NameError> {
        let name = validate_name(name)?;
        let mut tops = self.tree.top_level(nodes);
        if tops.is_empty() {
            return Ok(None);
        }
        let order = self.tree.preorder_index();
        tops.sort_by_key(|n| order.get(n).copied().unwrap_or(usize::MAX));
        // 共同父節點：祖先鏈（含樹根、不含自己）的最長共同前綴的最後一個。
        let chains: Vec<Vec<NodeId>> = tops
            .iter()
            .map(|&t| {
                let mut c = vec![ROOT];
                c.extend(self.tree.full_path(t));
                c.pop();
                c
            })
            .collect();
        let mut common = 0;
        while chains
            .iter()
            .all(|c| c.len() > common && c[common] == chains[0][common])
        {
            common += 1;
        }
        let p = chains[0][common - 1];
        let mut anchor = tops[0];
        while self.tree.parent(anchor) != Some(p) {
            anchor = self.tree.parent(anchor).unwrap_or(ROOT);
        }
        let group_index = self.tree.sibling_number(anchor) - 1;
        let mut recs: Vec<MoveRec> = tops
            .iter()
            .map(|&n| MoveRec {
                node: n,
                from_parent: self.tree.parent(n).unwrap_or(ROOT),
                from_index: self.tree.sibling_number(n) - 1,
                from_name: self.tree.name(n).to_string(),
                to_parent: ROOT,
                to_index: 0,
                to_name: String::new(),
            })
            .collect();
        for r in &recs {
            self.tree.detach(r.node);
        }
        let group_name = self.tree.unique_child_name(p, &name);
        let group = self.tree.new_node(group_name.clone(), Uid::random());
        self.tree.attach_at(p, group_index, group);
        for (i, r) in recs.iter_mut().enumerate() {
            let n = self.tree.unique_child_name(group, &r.from_name);
            self.tree.rename_detached(r.node, n.clone());
            self.tree.attach_at(group, i, r.node);
            r.to_parent = group;
            r.to_index = i;
            r.to_name = n;
        }
        self.history.record(Step::Wrap {
            group,
            parent: p,
            index: group_index,
            name: group_name,
            recs,
        });
        Ok(Some(self.edited(
            EditAction::Group,
            vec![group],
            Some(group),
        )))
    }

    /// 群組取名：最新一步就是這次的 Wrap 且名稱還沒改過時直接改名、不另記一步。
    pub fn name_group(&mut self, group: NodeId, name: &str) -> Option<TreeEdited> {
        let name = validate_name(name).ok()?;
        if !self.tree.contains(group) || name == self.tree.name(group) {
            return None;
        }
        let current = self.tree.name(group).to_string();
        let fresh = matches!(self.history.last_mut(), Some(Step::Wrap { group: g, name: n, .. }) if *g == group && *n == current);
        if !fresh {
            return self.rename(group, &name);
        }
        let parent = self.tree.parent(group)?;
        let new = self.tree.unique_child_name(parent, &name);
        self.tree.rename(group, new.clone());
        if let Some(Step::Wrap { name: n, .. }) = self.history.last_mut() {
            *n = new;
        }
        Some(self.edited(EditAction::Rename, vec![group], Some(group)))
    }

    /// 只在最新一步是 Wrap 時有效：復原它，不放進重做清單。
    pub fn cancel_group(&mut self) -> Option<TreeEdited> {
        if !matches!(self.history.last_mut(), Some(Step::Wrap { .. })) {
            return None;
        }
        let r = self.history.discard_last(&mut self.tree)?;
        Some(self.edited(EditAction::CancelGroup, r.nodes, r.focus))
    }

    /// 有歷史的取消選取。
    pub fn deselect(&mut self) -> bool {
        let Some(sel) = self.selection() else {
            return false;
        };
        self.history.record(Step::Deselect(sel));
        self.selection = None;
        true
    }

    pub fn undo(&mut self) -> Option<TreeEdited> {
        let r = self.history.undo(&mut self.tree)?;
        self.after_history(r, EditAction::Undo)
    }

    pub fn redo(&mut self) -> Option<TreeEdited> {
        let r = self.history.redo(&mut self.tree)?;
        self.after_history(r, EditAction::Redo)
    }

    fn after_history(
        &mut self,
        r: crate::history::Applied,
        action: EditAction,
    ) -> Option<TreeEdited> {
        if r.clears_selection {
            self.selection = None;
        }
        if r.tree_changed {
            return Some(self.edited(action, r.nodes, r.focus));
        }
        if let Some(f) = r.focus.filter(|&f| self.tree.contains(f)) {
            self.select(Some(f));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §14.5 的測試樹。
    fn test_doc() -> (Document, [NodeId; 6]) {
        let mut t = Tree::new();
        let i1 = t.add_path(&["Root", "Item 01"]).unwrap();
        let i2 = t.add_path(&["Root", "Item 02"]).unwrap();
        let i4 = t.add_path(&["Root", "Item 03", "Item 04"]).unwrap();
        let i5 = t.add_path(&["Root", "Item 03", "Item 05"]).unwrap();
        let root = t.parent(i1).unwrap();
        let i3 = t.parent(i4).unwrap();
        let mut d = Document::from_tree(t, None, UNTITLED.into(), None);
        d.select(Some(root));
        (d, [root, i1, i2, i3, i4, i5])
    }

    fn names(d: &Document, p: NodeId) -> Vec<String> {
        d.tree()
            .children(p)
            .iter()
            .map(|&c| d.tree().name(c).to_string())
            .collect()
    }

    #[test]
    fn new_blank_has_selected_root() {
        let d = Document::new_blank();
        assert_eq!(names(&d, ROOT), ["Root"]);
        assert_eq!(d.selection(), Some(d.tree().children(ROOT)[0]));
        assert!(!d.dirty);
    }

    #[test]
    fn delete_across_parents_undoes_in_one_step_with_same_ids() {
        let (mut d, [root, _i1, i2, _i3, i4, _]) = test_doc();
        let uid = d.tree().uid(i4);
        d.delete(&[i2, i4]).unwrap();
        assert_eq!(names(&d, root), ["Item 01", "Item 03"]);
        d.undo().unwrap();
        assert_eq!(d.tree().children(root)[1], i2);
        assert_eq!(d.tree().sibling_number(i4), 1);
        assert_eq!(d.tree().uid(i4), uid);
    }

    #[test]
    fn deleting_everything_adds_root_in_same_step() {
        let (mut d, [root, ..]) = test_doc();
        d.delete(&[root]).unwrap();
        assert_eq!(names(&d, ROOT), ["Root"]);
        let new_root = d.tree().children(ROOT)[0];
        assert_ne!(new_root, root);
        assert_eq!(d.selection(), Some(new_root));
        d.undo().unwrap();
        assert_eq!(d.tree().children(ROOT), [root]);
        assert!(!d.can_undo());
    }

    #[test]
    fn move_into_same_name_renames_and_undo_restores() {
        let (mut d, [root, i1, _, i3, ..]) = test_doc();
        let x = d.insert(i3, 0, "Item 01").unwrap().nodes[0];
        assert_eq!(d.tree().name(x), "Item 01");
        d.move_nodes(&[i1], i3, 99, None).unwrap();
        assert_eq!(d.tree().name(i1), "Item 01 - 2");
        d.undo().unwrap();
        assert_eq!(d.tree().name(i1), "Item 01");
        assert_eq!(d.tree().children(root)[0], i1);
    }

    #[test]
    fn move_noop_is_rejected() {
        let (mut d, [root, i1, ..]) = test_doc();
        assert!(d.move_nodes(&[i1], root, 0, None).is_none());
        assert!(d.move_nodes(&[i1], root, 1, None).is_none());
        assert!(d.move_nodes(&[i1], root, 2, None).is_some());
        assert_eq!(names(&d, root), ["Item 02", "Item 01", "Item 03"]);
    }

    #[test]
    fn group_and_cancel_group() {
        let (mut d, [root, i1, i2, i3, ..]) = test_doc();
        let g = d.group(&[i2, i1], "New Group").unwrap().unwrap().nodes[0];
        assert_eq!(names(&d, root), ["New Group", "Item 03"]);
        assert_eq!(names(&d, g), ["Item 01", "Item 02"]);
        d.cancel_group().unwrap();
        assert_eq!(names(&d, root), ["Item 01", "Item 02", "Item 03"]);
        assert!(!d.can_redo());
        // 群組後取名不另記一步。
        let g = d.group(&[i3], "New Group").unwrap().unwrap().nodes[0];
        d.name_group(g, "Box").unwrap();
        assert_eq!(d.tree().name(g), "Box");
        d.undo().unwrap();
        assert_eq!(names(&d, root), ["Item 01", "Item 02", "Item 03"]);
        d.redo().unwrap();
        assert_eq!(names(&d, root), ["Item 01", "Item 02", "Box"]);
    }

    #[test]
    fn deselect_is_undoable_and_not_dirty() {
        let (mut d, [root, ..]) = test_doc();
        assert!(d.deselect());
        assert_eq!(d.selection(), None);
        assert!(d.undo().is_none());
        assert_eq!(d.selection(), Some(root));
        assert!(!d.dirty);
    }

    #[test]
    fn history_capacity_is_fifty() {
        let (mut d, [root, ..]) = test_doc();
        for i in 0..51 {
            d.insert(root, 0, &format!("n{i}")).unwrap();
        }
        let mut undos = 0;
        while d.undo().is_some() {
            undos += 1;
        }
        assert_eq!(undos, 50);
        assert!(names(&d, root).contains(&"n0".to_string()));
    }

    #[test]
    fn paste_avoids_duplicate_names_and_maps_uids() {
        let (mut d, [root, i1, ..]) = test_doc();
        let snap = d.tree().snapshot(i1);
        let (e, map) = d.paste(root, 0, &[snap.clone(), snap], None).unwrap();
        assert_eq!(
            names(&d, root)[..3],
            ["Item 01 - 2", "Item 01 - 3", "Item 01"]
        );
        assert_eq!(map.len(), 2);
        assert_ne!(map[0].1, map[0].0);
        assert_eq!(e.nodes.len(), 2);
        assert_eq!(d.selection(), Some(e.nodes[0]));
    }

    #[test]
    fn path_memory_returns_to_last_child() {
        let (mut d, [root, _, _, i3, _, i5]) = test_doc();
        d.select(Some(i5));
        d.select(Some(root));
        assert_eq!(d.last_child_of(root), Some(i3));
        assert_eq!(d.last_child_of(i3), Some(i5));
        d.delete(&[i5]).unwrap();
        assert_ne!(d.last_child_of(i3), Some(i5));
    }
}
