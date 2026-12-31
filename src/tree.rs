//! 樹資料模型（規格 §2.2、§3）：arena 加遞增的 `NodeId`，脫離的節點不回收。

use std::collections::HashMap;
use std::fmt;

/// 執行期間的節點身分。arena 只增不減，所以永遠不會被重複使用。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    /// arena 序號，匯出網頁時當節點的穩定識別。
    pub fn index(self) -> u32 {
        self.0
    }
}

/// 看不見的虛擬樹根。
pub const ROOT: NodeId = NodeId(0);

/// 永久 ID：128 位元，以 32 個小寫十六進位字元表示（§2.2）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Uid(u128);

impl Uid {
    pub fn random() -> Self {
        Uid(uuid::Uuid::new_v4().as_u128())
    }

    /// 只接受剛好 32 個小寫十六進位字元。
    pub fn parse(text: &str) -> Option<Uid> {
        let valid =
            text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !valid {
            return None;
        }
        u128::from_str_radix(text, 16).ok().map(Uid)
    }
}

impl fmt::Display for Uid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// 名稱不合法的原因（§3.2）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameError {
    Empty,
    Pipe,
}

/// 換行（CRLF、LF、CR 各算一個）換成一個空白，再 trim。
pub fn normalize_name(text: &str) -> String {
    let unified = text.replace("\r\n", " ").replace(['\r', '\n'], " ");
    unified.trim().to_string()
}

/// 正規化後驗證：不可空白、不可含 `|`。
pub fn validate_name(text: &str) -> Result<String, NameError> {
    let name = normalize_name(text);
    if name.is_empty() {
        Err(NameError::Empty)
    } else if name.contains('|') {
        Err(NameError::Pipe)
    } else {
        Ok(name)
    }
}

/// TaskNode 的狀態；一般節點是 `None`。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TaskState {
    ToDo,
    OnGoing,
    Done,
}

impl TaskState {
    /// Ctrl+T 的循環：To Do → On Going → Done → To Do。
    pub fn next(self) -> TaskState {
        match self {
            TaskState::ToDo => TaskState::OnGoing,
            TaskState::OnGoing => TaskState::Done,
            TaskState::Done => TaskState::ToDo,
        }
    }

    /// 檔案裡 `"type"` 的值。
    pub fn key(self) -> &'static str {
        match self {
            TaskState::ToDo => "to-do",
            TaskState::OnGoing => "on-going",
            TaskState::Done => "done",
        }
    }

    pub fn from_key(text: &str) -> Option<TaskState> {
        match text {
            "to-do" => Some(TaskState::ToDo),
            "on-going" => Some(TaskState::OnGoing),
            "done" => Some(TaskState::Done),
            _ => None,
        }
    }

    /// 由直屬 TaskNode 子節點推算：全部 Done → Done；全部 To Do → To Do；其他 → On Going。
    pub fn derive(states: impl IntoIterator<Item = TaskState>) -> Option<TaskState> {
        let (mut any, mut all_done, mut all_todo) = (false, true, true);
        for s in states {
            any = true;
            all_done &= s == TaskState::Done;
            all_todo &= s == TaskState::ToDo;
        }
        any.then_some(if all_done {
            TaskState::Done
        } else if all_todo {
            TaskState::ToDo
        } else {
            TaskState::OnGoing
        })
    }
}

/// 一棵子樹的獨立快照，用來複製（貼上、拖曳複製、剪貼簿）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Subtree {
    pub name: String,
    pub uid: Option<Uid>,
    pub task: Option<TaskState>,
    pub children: Vec<Subtree>,
}

#[derive(Clone, Debug)]
struct Node {
    uid: Option<Uid>,
    name: String,
    task: Option<TaskState>,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
    by_name: HashMap<String, NodeId>,
}

/// 有序、同層名稱唯一（區分大小寫）的森林。
#[derive(Clone, Debug)]
pub struct Tree {
    nodes: Vec<Node>,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    pub fn new() -> Self {
        Tree {
            nodes: vec![Node {
                uid: None,
                name: String::new(),
                task: None,
                parent: None,
                children: Vec::new(),
                by_name: HashMap::new(),
            }],
        }
    }

    fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    fn node_mut(&mut self, id: NodeId) -> &mut Node {
        &mut self.nodes[id.0 as usize]
    }

    // ---- 讀取 ----

    pub fn name(&self, id: NodeId) -> &str {
        &self.node(id).name
    }

    pub fn uid(&self, id: NodeId) -> Option<Uid> {
        self.node(id).uid
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.node(id).children
    }

    pub fn child_by_name(&self, parent: NodeId, name: &str) -> Option<NodeId> {
        self.node(parent).by_name.get(name).copied()
    }

    pub fn has_children(&self, id: NodeId) -> bool {
        !self.node(id).children.is_empty()
    }

    // ---- TaskNode ----

    pub fn task(&self, id: NodeId) -> Option<TaskState> {
        self.node(id).task
    }

    pub fn set_task(&mut self, id: NodeId, task: Option<TaskState>) {
        if id != ROOT {
            self.node_mut(id).task = task;
        }
    }

    /// 直屬子節點裡的 TaskNode 狀態。
    pub fn task_children(&self, id: NodeId) -> impl Iterator<Item = TaskState> + '_ {
        self.children(id).iter().filter_map(|&c| self.task(c))
    }

    pub fn has_task_children(&self, id: NodeId) -> bool {
        self.task_children(id).next().is_some()
    }

    /// 可以用 Ctrl+T 或勾選框切換：是 TaskNode，而且沒有 TaskNode 子節點。
    pub fn task_toggleable(&self, id: NodeId) -> bool {
        self.task(id).is_some() && !self.has_task_children(id)
    }

    /// 由直屬 TaskNode 子節點推算的狀態；沒有 TaskNode 子節點時是 None。
    pub fn derived_task(&self, id: NodeId) -> Option<TaskState> {
        TaskState::derive(self.task_children(id))
    }

    /// 從 `start` 往上推算：遇到第一個不是 TaskNode 的節點就停。
    /// `set` 收到每個要改的節點與新狀態（由呼叫端決定要不要記錄）。
    pub fn cascade_from(
        &mut self,
        start: NodeId,
        set: &mut dyn FnMut(&mut Tree, NodeId, TaskState),
    ) {
        let mut cur = start;
        while cur != ROOT && self.task(cur).is_some() {
            if let Some(d) = self.derived_task(cur)
                && self.task(cur) != Some(d)
            {
                set(self, cur, d);
            }
            match self.parent(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
    }

    /// `id` 與子孫裡有 TaskNode 子節點的 TaskNode 一律改成推算值（由下往上）。不記錄歷史。
    pub fn recompute_tasks(&mut self, id: NodeId) {
        let mut all = vec![id];
        all.extend(self.descendants(id));
        for &n in all.iter().rev() {
            if n != ROOT
                && self.task(n).is_some()
                && let Some(d) = self.derived_task(n)
            {
                self.node_mut(n).task = Some(d);
            }
        }
    }

    /// 樹根為 0，第一層為 1。脫離的節點以它所在的片段計算。
    pub fn depth(&self, id: NodeId) -> usize {
        let mut depth = 0;
        let mut cur = id;
        while let Some(p) = self.parent(cur) {
            depth += 1;
            cur = p;
        }
        if cur == ROOT { depth } else { depth + 1 }
    }

    /// 在兄弟間的位置（1 起算）；樹根與脫離節點為 0。
    pub fn sibling_number(&self, id: NodeId) -> usize {
        match self.parent(id) {
            Some(p) => self
                .children(p)
                .iter()
                .position(|&c| c == id)
                .map_or(0, |i| i + 1),
            None => 0,
        }
    }

    pub fn is_detached(&self, id: NodeId) -> bool {
        id != ROOT && self.parent(id).is_none()
    }

    /// 沿父節點往上走得到樹根（樹根本身不算「在樹裡」的節點）。
    pub fn contains(&self, id: NodeId) -> bool {
        if id == ROOT || id.0 as usize >= self.nodes.len() {
            return false;
        }
        let mut cur = id;
        while let Some(p) = self.parent(cur) {
            if p == ROOT {
                return true;
            }
            cur = p;
        }
        false
    }

    /// 沿父節點往上找；自己不算。
    pub fn is_descendant_of(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut cur = self.parent(id);
        while let Some(p) = cur {
            if p == ancestor {
                return true;
            }
            cur = self.parent(p);
        }
        false
    }

    /// 從第一層到自己，不含樹根。
    pub fn full_path(&self, id: NodeId) -> Vec<NodeId> {
        let mut path = Vec::new();
        let mut cur = id;
        while cur != ROOT {
            path.push(cur);
            match self.parent(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
        path.reverse();
        path
    }

    pub fn path_names(&self, id: NodeId) -> Vec<&str> {
        self.full_path(id)
            .into_iter()
            .map(|n| self.name(n))
            .collect()
    }

    /// 前序走訪，不含自己。
    pub fn descendants(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.children(id).iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(self.children(n).iter().rev());
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.children(ROOT).is_empty()
    }

    pub fn node_count(&self) -> usize {
        self.descendants(ROOT).len()
    }

    pub fn leaves(&self) -> Vec<NodeId> {
        self.descendants(ROOT)
            .into_iter()
            .filter(|&n| !self.has_children(n))
            .collect()
    }

    /// 所有葉節點深度的最大值；空樹為 0。
    pub fn height(&self) -> usize {
        fn walk(tree: &Tree, id: NodeId, depth: usize) -> usize {
            tree.children(id)
                .iter()
                .map(|&c| walk(tree, c, depth + 1))
                .max()
                .unwrap_or(depth)
        }
        walk(self, ROOT, 0)
    }

    // ---- 名稱 ----

    pub fn unique_child_name(&self, parent: NodeId, base: &str) -> String {
        if self.child_by_name(parent, base).is_none() {
            return base.to_string();
        }
        (2..)
            .map(|i| format!("{base} - {i}"))
            .find(|candidate| self.child_by_name(parent, candidate).is_none())
            .unwrap_or_default()
    }

    // ---- 結構原語 ----

    /// 建立一個脫離的新節點。
    pub fn new_node(&mut self, name: String, uid: Uid) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            uid: Some(uid),
            name,
            task: None,
            parent: None,
            children: Vec::new(),
            by_name: HashMap::new(),
        });
        id
    }

    /// 有同名子節點就回傳它，否則加在最後面。不驗證名稱（讀檔用）。
    pub fn get_or_add_child(&mut self, parent: NodeId, name: &str) -> NodeId {
        if let Some(existing) = self.child_by_name(parent, name) {
            return existing;
        }
        let id = self.new_node(name.to_string(), Uid::random());
        let end = self.children(parent).len();
        self.attach_at(parent, end, id);
        id
    }

    /// 從第一層逐層 `get_or_add_child`；先檢查整條路徑再動樹。
    pub fn add_path<S: AsRef<str>>(&mut self, names: &[S]) -> Option<NodeId> {
        if names.is_empty() {
            return None;
        }
        if names
            .iter()
            .any(|n| n.as_ref().trim().is_empty() || n.as_ref().contains('|'))
        {
            return None;
        }
        let mut cur = ROOT;
        for name in names {
            cur = self.get_or_add_child(cur, name.as_ref());
        }
        Some(cur)
    }

    /// 從父節點移除；節點與子孫保留，只是脫離。
    pub fn detach(&mut self, id: NodeId) {
        assert!(id != ROOT, "樹根不能 detach");
        let Some(parent) = self.parent(id) else {
            return;
        };
        let name = self.name(id).to_string();
        let p = self.node_mut(parent);
        p.children.retain(|&c| c != id);
        p.by_name.remove(&name);
        self.node_mut(id).parent = None;
    }

    /// 把脫離的節點原封不動接回去，位置夾到頭或尾。
    pub fn attach_at(&mut self, parent: NodeId, position: usize, id: NodeId) {
        assert!(self.is_detached(id), "只能接回脫離的節點");
        assert!(
            id != parent && !self.is_descendant_of(parent, id),
            "不能接到自己底下"
        );
        let name = self.name(id).to_string();
        assert!(
            self.child_by_name(parent, &name).is_none(),
            "同層名稱重複：{name}"
        );
        let p = self.node_mut(parent);
        let at = position.min(p.children.len());
        p.children.insert(at, id);
        p.by_name.insert(name, id);
        self.node_mut(id).parent = Some(parent);
    }

    pub fn rename_detached(&mut self, id: NodeId, name: String) {
        assert!(self.is_detached(id));
        self.node_mut(id).name = name;
    }

    /// 改接在樹上的節點名稱；呼叫端已確認不重複。
    pub fn rename(&mut self, id: NodeId, name: String) {
        let parent = self.parent(id).expect("rename 需要父節點");
        let old = std::mem::replace(&mut self.node_mut(id).name, name.clone());
        let p = self.node_mut(parent);
        p.by_name.remove(&old);
        p.by_name.insert(name, id);
    }

    /// 一次改好幾個名稱：同一層的名稱可以互換。呼叫端已確認改完之後不重複。
    pub fn rename_all<'a>(&mut self, names: impl Iterator<Item = (NodeId, &'a str)> + Clone) {
        for (id, _) in names.clone() {
            let parent = self.parent(id).expect("rename 需要父節點");
            let old = std::mem::take(&mut self.node_mut(id).name);
            self.node_mut(parent).by_name.remove(&old);
        }
        for (id, name) in names {
            let parent = self.parent(id).expect("rename 需要父節點");
            self.node_mut(id).name = name.to_string();
            self.node_mut(parent).by_name.insert(name.to_string(), id);
        }
    }

    // ---- 子樹快照與複製 ----

    pub fn snapshot(&self, id: NodeId) -> Subtree {
        Subtree {
            name: self.name(id).to_string(),
            uid: self.uid(id),
            task: self.task(id),
            children: self
                .children(id)
                .iter()
                .map(|&c| self.snapshot(c))
                .collect(),
        }
    }

    /// 把快照複製成新節點，插在 `position`（夾到頭或尾）。每個複本都有新的 uid，
    /// 回傳新節點與「來源 uid → 複本 uid」的對照。
    pub fn insert_copy_at(
        &mut self,
        parent: NodeId,
        position: usize,
        source: &Subtree,
        new_name: String,
    ) -> (NodeId, Vec<(Uid, Uid)>) {
        let mut map = Vec::new();
        let id = self.build_copy(source, new_name, &mut map);
        self.attach_at(parent, position, id);
        (id, map)
    }

    fn build_copy(&mut self, source: &Subtree, name: String, map: &mut Vec<(Uid, Uid)>) -> NodeId {
        let uid = Uid::random();
        if let Some(src) = source.uid {
            map.push((src, uid));
        }
        let id = self.new_node(name, uid);
        self.node_mut(id).task = source.task;
        for child in &source.children {
            // 來源本身同層唯一；剪貼簿第一層之外也一樣，保險起見仍避開同名。
            let child_name = self.unique_child_name(id, &child.name);
            let c = self.build_copy(child, child_name, map);
            let end = self.children(id).len();
            self.attach_at(id, end, c);
        }
        id
    }

    /// 由第一層快照組出一棵新樹（剪貼簿）：保留 uid，第一層允許同名，所以只用來序列化。
    pub fn snapshots(&self, ids: &[NodeId]) -> Vec<Subtree> {
        ids.iter().map(|&id| self.snapshot(id)).collect()
    }

    /// 由快照建立一棵樹（保留 uid；同層同名的後者改名）。
    pub fn from_subtrees(roots: &[Subtree]) -> Tree {
        let mut tree = Tree::new();
        fn build(tree: &mut Tree, parent: NodeId, s: &Subtree) {
            let name = tree.unique_child_name(parent, &s.name);
            let id = tree.new_node(name, s.uid.unwrap_or_else(Uid::random));
            tree.set_task(id, s.task);
            let end = tree.children(parent).len();
            tree.attach_at(parent, end, id);
            for c in &s.children {
                build(tree, id, c);
            }
        }
        for r in roots {
            build(&mut tree, ROOT, r);
        }
        tree
    }

    /// 選取項目的匯出範圍：從各節點的最近共同祖先開始，只保留通往各節點的路徑，
    /// 以及各節點的整個子樹（保留 uid 與原本的順序）。共同祖先是樹根時，第一層可能有多個節點。
    /// 回傳新樹與「原節點 → 新節點」的對照。
    pub fn selection_subtree(&self, nodes: &[NodeId]) -> (Tree, HashMap<NodeId, NodeId>) {
        let mut out = Tree::new();
        let mut map = HashMap::new();
        let tops = self.top_level(nodes);
        let paths: Vec<Vec<NodeId>> = tops.iter().map(|&t| self.full_path(t)).collect();
        let Some(first) = paths.first() else {
            return (out, map);
        };
        // 共同前綴的長度；最後一個就是最近共同祖先。
        let common = paths.iter().fold(first.len(), |k, p| {
            k.min(first.iter().zip(p).take_while(|(a, b)| a == b).count())
        });
        let mut keep: std::collections::HashSet<NodeId> = std::collections::HashSet::new();
        for (path, &top) in paths.iter().zip(&tops) {
            keep.extend(&path[common.saturating_sub(1)..]);
            keep.extend(self.descendants(top));
        }
        fn copy(
            src: &Tree,
            out: &mut Tree,
            map: &mut HashMap<NodeId, NodeId>,
            keep: &std::collections::HashSet<NodeId>,
            parent: NodeId,
            n: NodeId,
        ) {
            let id = out.new_node(
                src.name(n).to_string(),
                src.uid(n).unwrap_or_else(Uid::random),
            );
            out.set_task(id, src.task(n));
            let end = out.children(parent).len();
            out.attach_at(parent, end, id);
            map.insert(n, id);
            for &c in src.children(n).iter().filter(|c| keep.contains(c)) {
                copy(src, out, map, keep, id, c);
            }
        }
        let starts: Vec<NodeId> = if common == 0 {
            self.children(ROOT)
                .iter()
                .copied()
                .filter(|c| keep.contains(c))
                .collect()
        } else {
            vec![first[common - 1]]
        };
        for n in starts {
            copy(self, &mut out, &mut map, &keep, ROOT, n);
        }
        (out, map)
    }

    /// 「頂層節點」：祖先也在清單裡的拿掉，保留原順序；也拿掉不在樹裡的與重複的。
    pub fn top_level(&self, ids: &[NodeId]) -> Vec<NodeId> {
        let set: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
        let mut seen = std::collections::HashSet::new();
        ids.iter()
            .copied()
            .filter(|&n| self.contains(n))
            .filter(|&n| {
                !self
                    .full_path(n)
                    .iter()
                    .rev()
                    .skip(1)
                    .any(|a| set.contains(a))
            })
            .filter(|&n| seen.insert(n))
            .collect()
    }

    /// 前序位置（排序用）。
    pub fn preorder_index(&self) -> HashMap<NodeId, usize> {
        self.descendants(ROOT)
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, i))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(tree: &Tree, id: NodeId) -> String {
        let kids: Vec<String> = tree.children(id).iter().map(|&c| shape(tree, c)).collect();
        if kids.is_empty() {
            tree.name(id).to_string()
        } else {
            format!("{}({})", tree.name(id), kids.join(","))
        }
    }

    #[test]
    fn selection_subtree_starts_at_common_ancestor() {
        let mut t = Tree::new();
        let x1 = t.add_path(&["R", "A", "X", "X1"]).unwrap();
        let y = t.add_path(&["R", "A", "Y"]).unwrap();
        t.add_path(&["R", "A", "Z"]);
        let b1 = t.add_path(&["R", "B", "B1"]).unwrap();
        let s = t.add_path(&["S"]).unwrap();
        let x = t.parent(x1).unwrap();
        let a = t.parent(x).unwrap();
        let sub = |ids: &[NodeId]| shape(&t.selection_subtree(ids).0, ROOT);
        // 單一節點：就是它的子樹。
        assert_eq!(sub(&[x]), "(X(X1))");
        // 同一個父節點：從父節點開始，不含沒選的兄弟 Z。
        assert_eq!(sub(&[x, y]), "(A(X(X1),Y))");
        // 祖先與子孫都選時只算頂層。
        assert_eq!(sub(&[a, x1]), "(A(X(X1),Y,Z))");
        // 跨分支：從 R 開始，只保留路徑。
        assert_eq!(sub(&[y, b1]), "(R(A(Y),B(B1)))");
        // 沒有共同祖先：第一層有多個節點。
        assert_eq!(sub(&[b1, s]), "(R(B(B1)),S)");
        assert_eq!(sub(&[]), "");
        let (out, map) = t.selection_subtree(&[x, y]);
        assert_eq!(out.uid(map[&y]), t.uid(y));
    }

    #[test]
    fn derive_and_cascade_stop_at_normal_node() {
        use TaskState::*;
        assert_eq!(TaskState::derive([Done, Done]), Some(Done));
        assert_eq!(TaskState::derive([ToDo, ToDo]), Some(ToDo));
        assert_eq!(TaskState::derive([ToDo, Done]), Some(OnGoing));
        assert_eq!(TaskState::derive([]), None);
        assert_eq!(ToDo.next().next().next(), ToDo);

        let mut t = Tree::new();
        let leaf = t.add_path(&["N", "P", "L"]).unwrap();
        let other = t.add_path(&["N", "P", "M"]).unwrap();
        let p = t.parent(leaf).unwrap();
        let n = t.parent(p).unwrap();
        t.set_task(p, Some(ToDo));
        t.set_task(leaf, Some(Done));
        t.set_task(other, Some(Done));
        assert!(!t.task_toggleable(p) && t.task_toggleable(leaf));
        let mut changed = Vec::new();
        t.cascade_from(p, &mut |t, id, s| {
            changed.push(id);
            t.set_task(id, Some(s));
        });
        assert_eq!(changed, [p]);
        assert_eq!(t.task(p), Some(Done));
        // 一般祖先不被改。
        assert_eq!(t.task(n), None);
        // 一般子節點不算。
        t.add_path(&["N", "P", "X"]);
        assert_eq!(t.derived_task(p), Some(Done));
        assert_eq!(t.snapshot(p).children[0].task, Some(Done));
    }

    #[test]
    fn uid_roundtrip_and_validation() {
        let u = Uid::random();
        let s = u.to_string();
        assert_eq!(s.len(), 32);
        assert_eq!(Uid::parse(&s), Some(u));
        assert_eq!(
            Uid::parse(&s.to_uppercase()),
            if s.chars().any(|c| c.is_ascii_alphabetic()) {
                None
            } else {
                Some(u)
            }
        );
        assert_eq!(Uid::parse("abc"), None);
    }

    #[test]
    fn names_normalize_and_validate() {
        assert_eq!(normalize_name("  A\r\nB\rC\nD  "), "A B C D");
        assert_eq!(validate_name("  "), Err(NameError::Empty));
        assert_eq!(validate_name("a|b"), Err(NameError::Pipe));
        assert_eq!(validate_name(" x "), Ok("x".into()));
    }

    #[test]
    fn unique_names_are_case_sensitive() {
        let mut t = Tree::new();
        t.add_path(&["X"]);
        t.add_path(&["X - 2"]);
        assert_eq!(t.unique_child_name(ROOT, "x"), "x");
        assert_eq!(t.unique_child_name(ROOT, "X"), "X - 3");
    }

    #[test]
    fn add_path_merges_and_detach_keeps_node() {
        let mut t = Tree::new();
        let b = t.add_path(&["A", "B"]).unwrap();
        t.add_path(&["A", "C"]);
        assert_eq!(t.node_count(), 3);
        assert!(t.add_path(&["A", "x|y"]).is_none());
        assert_eq!(t.node_count(), 3);
        let a = t.parent(b).unwrap();
        t.detach(a);
        assert!(!t.contains(b));
        assert!(t.is_detached(a));
        t.attach_at(ROOT, 0, a);
        assert!(t.contains(b));
        assert_eq!(t.height(), 2);
    }
}
