//! 單一 Document（§2.3、§3.4～§3.6、§4.4、§6.1）：樹 + 歷史 + 選取，所有改樹的動作都在這裡。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::history::{History, MoveRec, Step, TaskChange};
use crate::tree::{NameError, NodeId, ROOT, Subtree, TaskState, Tree, Uid, validate_name};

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
    /// 切換待辦狀態或節點樣式。
    Task,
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
        // 檔案裡的推算狀態不可靠（手改 JSON），一律以子節點推算為準。
        tree.recompute_tasks(ROOT);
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
        self.insert_with(parent, position, name, None)
    }

    /// 插入新節點；`task` 是新節點的 TaskNode 狀態（新增兄弟時繼承參考節點）。
    pub fn insert_with(
        &mut self,
        parent: NodeId,
        position: usize,
        name: &str,
        task: Option<TaskState>,
    ) -> Option<TreeEdited> {
        if !self.parent_ok(parent) {
            return None;
        }
        let name = validate_name(name).ok()?;
        let name = self.tree.unique_child_name(parent, &name);
        let id = self.tree.new_node(name, Uid::random());
        self.tree.set_task(id, task);
        let pos = position.min(self.tree.children(parent).len());
        self.tree.attach_at(parent, pos, id);
        self.record_with_cascade(
            Step::Structure {
                parent,
                items: vec![(pos, id)],
                inserted: true,
            },
            &[parent],
        );
        Some(self.edited(EditAction::Insert, vec![id], Some(id)))
    }

    // ---- TaskNode ----

    /// 改一個節點的狀態並記進 `changes`（同一個節點只留最早的 before）。
    fn track(&mut self, changes: &mut Vec<TaskChange>, node: NodeId, after: Option<TaskState>) {
        track(&mut self.tree, changes, node, after);
    }

    /// 從每個起點往上連動，回傳改到的節點。
    fn cascade(&mut self, starts: &[NodeId], changes: &mut Vec<TaskChange>) {
        for &s in starts {
            if s == ROOT || !self.tree.contains(s) {
                continue;
            }
            self.tree
                .cascade_from(s, &mut |t, id, st| track(t, changes, id, Some(st)));
        }
    }

    /// 記一步結構異動；有連動時和它的狀態快照合成同一步。
    fn record_with_cascade(&mut self, step: Step, starts: &[NodeId]) {
        let mut changes = Vec::new();
        self.cascade(starts, &mut changes);
        changes.retain(|c| c.before != c.after);
        if changes.is_empty() {
            self.history.record(step);
            return;
        }
        self.history.begin();
        self.history.record(step);
        self.history.record(Step::SetTask {
            targets: Vec::new(),
            changes,
        });
        self.history.end();
    }

    /// 依前序排好、去掉不在樹裡與重複的。
    fn in_tree_order(&self, nodes: &[NodeId]) -> Vec<NodeId> {
        let order = self.tree.preorder_index();
        let mut list: Vec<NodeId> = nodes
            .iter()
            .copied()
            .filter(|n| order.contains_key(n))
            .collect();
        list.sort_by_key(|n| order[n]);
        list.dedup();
        list
    }

    /// Ctrl+T 有沒有可以切換的節點。
    pub fn can_toggle_task(&self, nodes: &[NodeId]) -> bool {
        nodes
            .iter()
            .any(|&n| self.tree.contains(n) && self.tree.task_toggleable(n))
    }

    /// Ctrl+T：只切換沒有 TaskNode 子節點的 TaskNode，統一成第一個（依樹的順序）的下一個狀態。
    pub fn toggle_task(&mut self, nodes: &[NodeId]) -> Option<TreeEdited> {
        let list = self.in_tree_order(nodes);
        let targets: Vec<NodeId> = list
            .iter()
            .copied()
            .filter(|&n| self.tree.task_toggleable(n))
            .collect();
        let next = self.tree.task(*targets.first()?)?.next();
        let mut changes = Vec::new();
        for &t in &targets {
            self.track(&mut changes, t, Some(next));
        }
        let parents: Vec<NodeId> = targets
            .iter()
            .filter_map(|&t| self.tree.parent(t))
            .collect();
        self.cascade(&parents, &mut changes);
        self.finish_task(targets, changes, list)
    }

    /// Ctrl+Shift+T：切換節點樣式。第一個（依樹的順序）是一般節點時，選取中的一般節點都變成 TaskNode
    /// （有 TaskNode 子節點的用推算值，否則 To Do；原本是 TaskNode 的不動）；否則選取中的 TaskNode 都變回一般節點。
    pub fn toggle_kind(&mut self, nodes: &[NodeId]) -> Option<TreeEdited> {
        let list = self.in_tree_order(nodes);
        let to_task = self.tree.task(*list.first()?).is_none();
        let targets: Vec<NodeId> = list
            .iter()
            .copied()
            .filter(|&n| self.tree.task(n).is_none() == to_task)
            .collect();
        let mut changes = Vec::new();
        if to_task {
            for &t in &targets {
                self.track(&mut changes, t, Some(TaskState::ToDo));
            }
            // 由下往上推算，子節點先定好。
            for &t in targets.iter().rev() {
                self.cascade(&[t], &mut changes);
            }
        } else {
            for &t in &targets {
                self.track(&mut changes, t, None);
            }
            let parents: Vec<NodeId> = targets
                .iter()
                .filter_map(|&t| self.tree.parent(t))
                .collect();
            self.cascade(&parents, &mut changes);
        }
        self.finish_task(targets, changes, list)
    }

    fn finish_task(
        &mut self,
        targets: Vec<NodeId>,
        mut changes: Vec<TaskChange>,
        nodes: Vec<NodeId>,
    ) -> Option<TreeEdited> {
        changes.retain(|c| c.before != c.after);
        if changes.is_empty() {
            return None;
        }
        self.history.record(Step::SetTask { targets, changes });
        let sel = self.selection();
        Some(self.edited(EditAction::Task, nodes, sel))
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

    /// 一次改好幾個名稱，復原也是一步，選取不變。同一層撞名時依 [`Tree::unique_child_name`] 的規則編號。
    /// 第二個值是名稱無效而略過的個數。
    pub fn rename_many(&mut self, names: &[(NodeId, String)]) -> (Option<TreeEdited>, usize) {
        let mut invalid = 0;
        let mut wanted: Vec<(NodeId, String)> = Vec::new();
        for (n, name) in names.iter().filter(|(n, _)| self.tree.contains(*n)) {
            match validate_name(name) {
                Ok(name) if name != self.tree.name(*n) => wanted.push((*n, name)),
                Ok(_) => {}
                Err(_) => invalid += 1,
            }
        }
        if wanted.is_empty() {
            return (None, invalid);
        }
        let changing: HashSet<NodeId> = wanted.iter().map(|w| w.0).collect();
        // 每個父節點底下不改名的名稱先佔住，再依序分配。
        let mut taken: HashMap<NodeId, HashSet<String>> = HashMap::new();
        let mut recs = Vec::new();
        for (n, name) in wanted {
            let Some(parent) = self.tree.parent(n) else {
                continue;
            };
            let used = taken.entry(parent).or_insert_with(|| {
                let fixed = self.tree.children(parent).iter();
                fixed
                    .filter(|c| !changing.contains(c))
                    .map(|&c| self.tree.name(c).to_string())
                    .collect()
            });
            let new = std::iter::once(name.clone())
                .chain((2..).map(|i| format!("{name} - {i}")))
                .find(|c| !used.contains(c))
                .unwrap_or_default();
            used.insert(new.clone());
            recs.push((n, self.tree.name(n).to_string(), new));
        }
        self.tree
            .rename_all(recs.iter().map(|(n, _, new)| (*n, new.as_str())));
        let nodes = recs.iter().map(|r| r.0).collect();
        self.history.record(Step::RenameAll(recs));
        let selection = self.selection;
        (
            Some(self.edited(EditAction::Rename, nodes, selection)),
            invalid,
        )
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
            // 外部剪貼簿的推算狀態可能不一致：新節點本身不必記錄，復原時整個拿掉。
            self.tree.recompute_tasks(id);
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
        self.record_with_cascade(
            Step::Structure {
                parent,
                items,
                inserted: true,
            },
            &[parent],
        );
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
        let parents: Vec<NodeId> = groups.iter().map(|(p, _)| *p).collect();
        let mut changes = Vec::new();
        self.cascade(&parents, &mut changes);
        changes.retain(|c| c.before != c.after);
        if !changes.is_empty() {
            self.history.record(Step::SetTask {
                targets: Vec::new(),
                changes,
            });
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
        let mut starts: Vec<NodeId> = recs.iter().map(|r| r.from_parent).collect();
        starts.push(parent);
        self.record_with_cascade(Step::Move(recs), &starts);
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
        let mut starts: Vec<NodeId> = recs.iter().map(|r| r.from_parent).collect();
        starts.push(p);
        self.record_with_cascade(
            Step::Wrap {
                group,
                parent: p,
                index: group_index,
                name: group_name,
                recs,
            },
            &starts,
        );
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
        let fresh = matches!(self.history.last_wrap_mut(), Some(Step::Wrap { group: g, name: n, .. }) if *g == group && *n == current);
        if !fresh {
            return self.rename(group, &name);
        }
        let parent = self.tree.parent(group)?;
        let new = self.tree.unique_child_name(parent, &name);
        self.tree.rename(group, new.clone());
        if let Some(Step::Wrap { name: n, .. }) = self.history.last_wrap_mut() {
            *n = new;
        }
        Some(self.edited(EditAction::Rename, vec![group], Some(group)))
    }

    /// 只在最新一步是 Wrap 時有效：復原它，不放進重做清單。
    pub fn cancel_group(&mut self) -> Option<TreeEdited> {
        self.history.last_wrap_mut()?;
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

/// 改一個節點的狀態並記進 `changes`（同一個節點只留最早的 before）。
fn track(tree: &mut Tree, changes: &mut Vec<TaskChange>, node: NodeId, after: Option<TaskState>) {
    match changes.iter_mut().find(|c| c.node == node) {
        Some(c) => c.after = after,
        None => changes.push(TaskChange {
            node,
            before: tree.task(node),
            after,
        }),
    }
    tree.set_task(node, after);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_many_is_one_step_and_keeps_names_unique() {
        let mut t = Tree::new();
        let ids: Vec<NodeId> = ["a", "aa", "x", "bad"]
            .iter()
            .map(|n| t.add_path(&["R", n]).unwrap())
            .collect();
        let mut d = Document::new_blank();
        d.tree = t;
        let names = |d: &Document| -> Vec<String> {
            ids.iter().map(|&n| d.tree.name(n).to_string()).collect()
        };
        // a → aa、aa → aaaa：舊的 aa 讓出來，不必編號；x 也變成 aa 才要編號。
        let to = ["aa", "aaaa", "aa", " | "].map(str::to_string);
        let list: Vec<_> = ids.iter().copied().zip(to).collect();
        let (edit, invalid) = d.rename_many(&list);
        assert_eq!((edit.unwrap().nodes.len(), invalid), (3, 1));
        assert_eq!(names(&d), ["aa", "aaaa", "aa - 2", "bad"]);
        d.undo();
        assert_eq!(names(&d), ["a", "aa", "x", "bad"]);
        assert!(!d.can_undo());
        d.redo();
        assert_eq!(names(&d), ["aa", "aaaa", "aa - 2", "bad"]);
        let parent = d.tree.parent(ids[0]).unwrap();
        assert_eq!(d.tree.child_by_name(parent, "aa"), Some(ids[0]));
        assert_eq!(d.tree.child_by_name(parent, "a"), None);
    }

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

    use TaskState::*;

    #[test]
    fn ctrl_t_cycles_only_toggleable_task_nodes() {
        let (mut d, [root, i1, i2, i3, i4, i5]) = test_doc();
        // 一般節點不動作。
        assert!(!d.can_toggle_task(&[i1]));
        assert!(d.toggle_task(&[i1]).is_none());
        d.toggle_kind(&[i1]).unwrap();
        assert_eq!(d.tree().task(i1), Some(ToDo));
        for want in [OnGoing, Done, ToDo] {
            d.toggle_task(&[i1]).unwrap();
            assert_eq!(d.tree().task(i1), Some(want));
        }
        assert!(d.dirty);
        // 多選：略過一般節點，以第一個可切換節點的下一個狀態為準。
        d.toggle_kind(&[i2]).unwrap();
        d.toggle_task(&[i2]).unwrap();
        assert_eq!(d.tree().task(i2), Some(OnGoing));
        d.toggle_task(&[i5, i2, i1, i4]).unwrap();
        assert_eq!(
            (d.tree().task(i1), d.tree().task(i2), d.tree().task(i4)),
            (Some(OnGoing), Some(OnGoing), None)
        );
        // 一次切換算一步。
        d.undo().unwrap();
        assert_eq!(
            (d.tree().task(i1), d.tree().task(i2)),
            (Some(ToDo), Some(OnGoing))
        );
        let _ = (root, i3);
    }

    #[test]
    fn toggle_kind_derives_parent_and_keeps_existing_states() {
        let (mut d, [root, _, _, i3, i4, i5]) = test_doc();
        d.toggle_kind(&[i4, i5]).unwrap();
        d.toggle_task(&[i4]).unwrap();
        d.toggle_task(&[i4]).unwrap();
        assert_eq!(d.tree().task(i4), Some(Done));
        // 一般父節點變 TaskNode：立刻推算；子節點原本的狀態不被洗掉。
        d.toggle_kind(&[i3, i4]).unwrap();
        assert_eq!(d.tree().task(i3), Some(OnGoing));
        assert_eq!(d.tree().task(i4), Some(Done));
        // 推算出來的父節點不能 Ctrl+T，但能變回一般節點。
        assert!(!d.can_toggle_task(&[i3]));
        assert!(d.toggle_task(&[i3]).is_none());
        d.toggle_task(&[i5]).unwrap();
        d.toggle_task(&[i5]).unwrap();
        assert_eq!(d.tree().task(i3), Some(Done));
        // 第一個是 TaskNode：全部變回一般節點，包含推算父節點。
        d.toggle_kind(&[i3, i5]).unwrap();
        assert_eq!((d.tree().task(i3), d.tree().task(i5)), (None, None));
        assert_eq!(d.tree().task(i4), Some(Done));
        let _ = root;
    }

    #[test]
    fn cascade_after_structure_edits_undoes_exactly() {
        let (mut d, [root, i1, _, i3, i4, i5]) = test_doc();
        // i3 是手動 Done 的 TaskNode（底下只有一般子節點）。
        d.toggle_kind(&[i3]).unwrap();
        d.toggle_task(&[i3]).unwrap();
        d.toggle_task(&[i3]).unwrap();
        assert_eq!(d.tree().task(i3), Some(Done));
        // 貼入 To Do 子節點：i3 變推算的 To Do；復原回到 Done。
        let mut snap = d.tree().snapshot(i1);
        snap.task = Some(ToDo);
        d.paste(i3, 0, &[snap], None).unwrap();
        assert_eq!(d.tree().task(i3), Some(ToDo));
        d.undo().unwrap();
        assert_eq!(d.tree().task(i3), Some(Done));
        d.redo().unwrap();
        assert_eq!(d.tree().task(i3), Some(ToDo));
        d.undo().unwrap();
        // 新增兄弟繼承：在 TaskNode 子節點旁插入 To Do，父節點跟著推算。
        d.toggle_kind(&[i4]).unwrap();
        d.toggle_task(&[i4]).unwrap();
        d.toggle_task(&[i4]).unwrap();
        assert_eq!(d.tree().task(i3), Some(Done));
        d.insert_with(i3, 1, "new", Some(ToDo)).unwrap();
        assert_eq!(d.tree().task(i3), Some(OnGoing));
        d.undo().unwrap();
        assert_eq!(d.tree().task(i3), Some(Done));
        // 刪除最後一個 TaskNode 子節點：父節點保留最後的狀態，恢復成可以切換。
        d.delete(&[i4]).unwrap();
        assert_eq!(d.tree().task(i3), Some(Done));
        assert!(d.can_toggle_task(&[i3]));
        // 群組連動後仍可取消群組。
        d.undo().unwrap();
        d.toggle_task(&[i4]).unwrap();
        assert_eq!(d.tree().task(i3), Some(ToDo));
        d.group(&[i4], "G").unwrap();
        assert_eq!(d.tree().task(i3), Some(ToDo));
        d.cancel_group().unwrap();
        assert_eq!(d.tree().parent(i4), Some(i3));
        let _ = (root, i5);
    }

    #[test]
    fn load_recomputes_derived_states() {
        let mut t = Tree::new();
        let a = t.add_path(&["P", "A"]).unwrap();
        let p = t.parent(a).unwrap();
        t.set_task(p, Some(ToDo));
        t.set_task(a, Some(Done));
        let d = Document::from_tree(t, None, UNTITLED.into(), None);
        assert_eq!(d.tree().task(p), Some(Done));
    }
}
