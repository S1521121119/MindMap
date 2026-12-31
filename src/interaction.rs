//! 畫布的互動規則（§6、§8.2、§8.4～§8.6），不碰 GPUI：雙軌選取、路徑記憶、數字跳轉、
//! 延遲剪下、拖曳落點。GPUI 層只把事件翻成這裡的呼叫。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::document::{Document, EditAction, TreeEdited};
use crate::layout::{self, BoxKind, Layout, TaskFilter};
use crate::tree::{NodeId, ROOT, Uid};

pub const ZOOM_STEPS: [f32; 17] = [
    20., 25., 33., 50., 67., 75., 90., 100., 110., 125., 150., 175., 200., 250., 300., 400., 500.,
];

/// 延遲剪下：節點先留在原位，記住剪貼簿內容的識別（§8.6、§12 D7）。
#[derive(Clone, Debug)]
pub struct PendingCut {
    pub nodes: Vec<NodeId>,
    pub clip_text: String,
}

/// 拖曳時可以接上的位置，畫成一個十字圓標（圖座標）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropPoint {
    pub parent: NodeId,
    /// 依移動前的順序算的位置。
    pub position: usize,
    /// 圓心。
    pub x: f32,
    pub y: f32,
    /// 圓標直徑。
    pub dia: f32,
    /// 感應半徑：游標離圓心在這個距離內才會接上。
    pub range: f32,
}

impl DropPoint {
    pub fn distance_to(&self, x: f32, y: f32) -> f32 {
        (self.x - x).hypot(self.y - y)
    }
    pub fn reached(&self, x: f32, y: f32) -> bool {
        self.distance_to(x, y) <= self.range
    }
}

/// 新增圓標在節點的哪一邊。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddSide {
    /// 上：插入在前面。
    Before,
    /// 右：插入子項。
    Child,
    /// 下：插入在後面。
    After,
}

/// 滑鼠靠近節點時浮現的新增圓標（圖座標）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AddMark {
    pub side: AddSide,
    /// 圓心。
    pub x: f32,
    pub y: f32,
    pub dia: f32,
}

impl AddMark {
    fn reached(&self, x: f32, y: f32) -> bool {
        (self.x - x).hypot(self.y - y) <= self.dia / 2.0 + ADD_HIT_MARGIN
    }
}

/// 圓標比圓周多出的點擊範圍。
const ADD_HIT_MARGIN: f32 = 2.0;
/// 方塊比這個矮（縮放不到 50% 左右）就不顯示新增圓標，免得蓋住整個節點。
const ADD_MIN_BOX_H: f32 = 10.0;

/// 浮現新增圓標的節點，以及游標正指著的那一個。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddHint {
    pub node: NodeId,
    pub hot: Option<AddSide>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteMode {
    After,
    Before,
    /// 貼成子節點，放在最後一個。
    Child,
    /// 貼成子節點，放在第一個。
    ChildFirst,
}

impl PasteMode {
    /// 貼成子節點時在 `parent` 底下的位置；不是子節點模式時回傳 None。
    pub fn child_position(self, tree: &crate::tree::Tree, parent: NodeId) -> Option<usize> {
        match self {
            PasteMode::Child => Some(tree.children(parent).len()),
            PasteMode::ChildFirst => Some(0),
            _ => None,
        }
    }
}

/// 兄弟節點間調整順序（`Alt+↑/↓/Home/End`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reorder {
    Up,
    Down,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Home,
    End,
}

/// 文件 + 畫面狀態 + 最近一次排版。
pub struct MindMap {
    pub doc: Document,
    pub layout: Rc<Layout>,
    marks: HashSet<NodeId>,
    pub anchor: Option<NodeId>,
    last_selected: Option<NodeId>,
    expanded: HashSet<NodeId>,
    pub show_index: bool,
    pub show_child_count: bool,
    /// 檢視 > 待辦的篩選；匯出一律不套用。
    pub task_filter: TaskFilter,
    pub zoom_percent: f32,
    pub placeholder: Option<(NodeId, usize)>,
    pub cut: Option<PendingCut>,
    digit: Option<(String, NodeId)>,
    /// 有文件的 uid（§10.9），由 app 維護。
    pub docs: HashSet<Uid>,
    /// 量字寬的快取（100% 縮放）。
    measure_cache: HashMap<String, f32>,
}

impl MindMap {
    pub fn new(doc: Document) -> Self {
        let mut m = MindMap {
            doc,
            layout: Rc::new(Layout::default()),
            marks: HashSet::new(),
            anchor: None,
            last_selected: None,
            expanded: HashSet::new(),
            show_index: false,
            show_child_count: false,
            task_filter: TaskFilter::default(),
            zoom_percent: 100.0,
            placeholder: None,
            cut: None,
            digit: None,
            docs: HashSet::new(),
            measure_cache: HashMap::new(),
        };
        m.after_select();
        m
    }

    /// 換樹：保留顯示設定與縮放，其他畫面狀態清空（§6.3）。
    pub fn replace_document(&mut self, doc: Document) {
        let (show_index, show_child_count, zoom, filter) = (
            self.show_index,
            self.show_child_count,
            self.zoom_percent,
            self.task_filter,
        );
        let docs = std::mem::take(&mut self.docs);
        let cache = std::mem::take(&mut self.measure_cache);
        *self = MindMap::new(doc);
        self.show_index = show_index;
        self.show_child_count = show_child_count;
        self.zoom_percent = zoom;
        self.task_filter = filter;
        self.docs = docs;
        self.measure_cache = cache;
    }

    /// 選取項目的匯出範圍（見 [`Tree::selection_subtree`]）做成一份獨立的心智圖：
    /// 沿用顯示設定、縮放、文件標記與展開狀態；共同祖先到各節點的路徑一律展開，不選取任何節點。
    /// 回傳的對照是「原節點 → 新節點」。
    pub fn part(&self, nodes: &[NodeId]) -> (MindMap, HashMap<NodeId, NodeId>) {
        let tree = self.doc.tree();
        let tops = tree.top_level(nodes);
        let (sub, map) = tree.selection_subtree(&tops);
        let doc = Document::from_tree(sub, None, self.doc.display_name.clone(), None);
        let mut m = MindMap::new(doc);
        m.doc.select(None);
        m.show_index = self.show_index;
        m.show_child_count = self.show_child_count;
        m.zoom_percent = self.zoom_percent;
        m.docs = self.docs.clone();
        for (&old, &new) in &map {
            let on_path = tops.iter().any(|&t| tree.is_descendant_of(t, old));
            if on_path || self.is_expanded(old) {
                m.set_expanded(new, true);
            }
        }
        (m, map)
    }

    // ---- 排版 ----

    /// 重新排版。`measure` 是 100% 縮放下的字寬（呼叫端負責量測，這裡負責快取）。
    pub fn relayout(&mut self, measure: &mut dyn FnMut(&str) -> f32, line_height: f32) {
        self.reselect_visible();
        self.layout = Rc::new(self.compute_layout(measure, line_height));
        let layout = &self.layout;
        self.marks.retain(|&n| {
            layout
                .boxes
                .iter()
                .any(|b| b.node == Some(n) && b.kind == BoxKind::Normal)
        });
    }

    /// 選取中的節點被待辦篩選藏起來時，選取移到最近一個還看得到的祖先（第一層永遠看得到）。
    fn reselect_visible(&mut self) {
        let Some(s) = self.selection() else {
            return;
        };
        let hidden = self.task_filter.hidden(self.doc.tree());
        if !hidden.contains(&s) {
            return;
        }
        let mut cur = s;
        while hidden.contains(&cur) {
            match self.doc.tree().parent(cur) {
                Some(p) if p != ROOT => cur = p,
                _ => break,
            }
        }
        self.marks.retain(|m| !hidden.contains(m));
        self.select(Some(cur));
    }

    /// 匯出用的排版：不套用待辦篩選。
    pub fn export_layout(
        &mut self,
        measure: &mut dyn FnMut(&str) -> f32,
        line_height: f32,
    ) -> Layout {
        let filter = std::mem::take(&mut self.task_filter);
        let out = self.compute_layout(measure, line_height);
        self.task_filter = filter;
        out
    }

    fn compute_layout(&mut self, measure: &mut dyn FnMut(&str) -> f32, line_height: f32) -> Layout {
        // 先把用得到的字串量好，排版本身只讀快取。
        let mut cache = std::mem::take(&mut self.measure_cache);
        let expanded = &self.expanded;
        let tree = self.doc.tree();
        let cut_nodes: HashSet<NodeId> = self
            .cut
            .as_ref()
            .map(|c| c.nodes.iter().copied().collect())
            .unwrap_or_default();
        let docs = &self.docs;
        let is_expanded = |n: NodeId| expanded.contains(&n);
        let is_cut = |n: NodeId| cut_nodes.contains(&n);
        let has_doc = |n: NodeId| tree.uid(n).is_some_and(|u| docs.contains(&u));
        let cell = std::cell::RefCell::new((&mut cache, measure));
        let m = |s: &str| {
            let mut guard = cell.borrow_mut();
            let (cache, measure) = &mut *guard;
            if let Some(&w) = cache.get(s) {
                return w;
            }
            let w = measure(s);
            cache.insert(s.to_string(), w);
            w
        };
        let options = layout::Options {
            selected: self.doc.selection(),
            is_expanded: &is_expanded,
            show_index: self.show_index,
            show_child_count: self.show_child_count,
            zoom: self.zoom_percent / 100.0,
            placeholder: self.placeholder,
            is_cut: &is_cut,
            has_doc: &has_doc,
            measure: &m,
            line_height,
            task_filter: self.task_filter,
        };
        let out = layout::layout(tree, &options);
        if cache.len() > 50_000 {
            cache.clear();
        }
        self.measure_cache = cache;
        out
    }

    pub fn is_drawn(&self, n: NodeId) -> bool {
        self.layout.is_drawn(n)
    }

    // ---- 展開 ----

    pub fn is_expanded(&self, n: NodeId) -> bool {
        self.expanded.contains(&n)
    }

    pub fn set_expanded(&mut self, n: NodeId, v: bool) {
        if !self.doc.tree().has_children(n) {
            return;
        }
        if v {
            self.expanded.insert(n);
        } else {
            self.expanded.remove(&n);
        }
    }

    pub fn toggle_expanded(&mut self, n: NodeId) {
        let v = !self.is_expanded(n);
        self.set_expanded(n, v);
    }

    /// 統一展開或摺疊 `targets`（只有自己這一層，沒有子節點的略過）：
    /// 只要有一個是收合的就全部展開，全部都展開時才全部摺疊。回傳有沒有做事。
    pub fn toggle_fold(&mut self, targets: &[NodeId]) -> bool {
        let targets: Vec<NodeId> = targets
            .iter()
            .copied()
            .filter(|&n| self.doc.tree().has_children(n))
            .collect();
        if targets.is_empty() {
            return false;
        }
        let expand = targets.iter().any(|&n| !self.is_expanded(n));
        for &n in &targets {
            self.set_expanded(n, expand);
        }
        // 選取的節點被收進去時，改選收合的那個祖先（最外層的）。
        if let Some(s) = self.selection().filter(|_| !expand) {
            let tree = self.doc.tree();
            let top = tree
                .top_level(&targets)
                .into_iter()
                .find(|&t| tree.is_descendant_of(s, t));
            if top.is_some() {
                self.select(top);
            }
        }
        true
    }

    /// 展開中的節點（存檔用）；沒有子節點的不算。
    pub fn expanded_uids(&self) -> HashSet<Uid> {
        let tree = self.doc.tree();
        self.expanded
            .iter()
            .filter(|&&n| tree.contains(n) && tree.has_children(n))
            .filter_map(|&n| tree.uid(n))
            .collect()
    }

    /// 展開 `uids` 裡的節點（開檔用）。
    pub fn expand_uids(&mut self, uids: &HashSet<Uid>) {
        for n in self.doc.tree().descendants(ROOT) {
            if self.doc.tree().uid(n).is_some_and(|u| uids.contains(&u)) {
                self.set_expanded(n, true);
            }
        }
    }

    /// 全部展開或摺疊：對每個目標與它所有非葉子孫。
    pub fn expand_all(&mut self, targets: &[NodeId], v: bool) {
        for &t in targets {
            let mut all = vec![t];
            all.extend(self.doc.tree().descendants(t));
            for n in all {
                self.set_expanded(n, v);
            }
        }
    }

    // ---- 選取 ----

    /// 選取改變時一律：記錄 last_selected、展開所有祖先。
    fn after_select(&mut self) {
        if let Some(s) = self.doc.selection() {
            self.last_selected = Some(s);
            let mut cur = self.doc.tree().parent(s);
            while let Some(p) = cur.filter(|&p| p != ROOT) {
                self.expanded.insert(p);
                cur = self.doc.tree().parent(p);
            }
        }
    }

    pub fn select(&mut self, n: Option<NodeId>) {
        self.doc.select(n);
        self.after_select();
    }

    pub fn selection(&self) -> Option<NodeId> {
        self.doc.selection()
    }

    /// 多選，依圖上的前序。
    pub fn marks(&self) -> Vec<NodeId> {
        self.layout
            .drawn_nodes()
            .into_iter()
            .filter(|n| self.marks.contains(n))
            .collect()
    }

    pub fn mark_set(&self) -> &HashSet<NodeId> {
        &self.marks
    }

    pub fn is_marked(&self, n: NodeId) -> bool {
        self.marks.contains(&n)
    }

    pub fn set_marks(&mut self, nodes: impl IntoIterator<Item = NodeId>) {
        self.marks = nodes.into_iter().collect();
    }

    pub fn clear_marks(&mut self) {
        self.marks.clear();
    }

    pub fn top_marks(&self) -> Vec<NodeId> {
        self.doc.tree().top_level(&self.marks())
    }

    /// Ctrl 手勢的起點。
    pub fn seed_marks(&self) -> Vec<NodeId> {
        if !self.marks.is_empty() {
            return self.marks();
        }
        self.selection()
            .filter(|&s| self.is_drawn(s))
            .into_iter()
            .collect()
    }

    /// 動作的對象：有多選時是頂層多選，否則是選取節點。
    pub fn edit_targets(&self) -> Vec<NodeId> {
        if self.marks.is_empty() {
            self.selection().into_iter().collect()
        } else {
            self.top_marks()
        }
    }

    /// 切換多選；取消時連同已多選的子孫一起取消。錨點移到該節點。
    pub fn toggle_mark(&mut self, n: NodeId) {
        // 沒有多選時，選取節點只是隱含的起點；切換它代表「標記它」，否則按下去看不到任何變化。
        if self.marks.is_empty() && self.selection() == Some(n) {
            self.marks.insert(n);
            self.anchor = Some(n);
            return;
        }
        let mut seed: HashSet<NodeId> = self.seed_marks().into_iter().collect();
        if seed.contains(&n) {
            let tree = self.doc.tree();
            seed.retain(|&m| m != n && !tree.is_descendant_of(m, n));
        } else {
            seed.insert(n);
        }
        self.marks = seed;
        self.anchor = Some(n);
    }

    pub fn select_all(&mut self) {
        self.marks = self.layout.drawn_nodes().into_iter().collect();
    }

    /// 點節點：清除多選、錨點與選取移到它。
    pub fn click_node(&mut self, n: NodeId) {
        self.marks.clear();
        self.anchor = Some(n);
        self.select(Some(n));
    }

    /// 點空白處或 Esc：清除多選，再以有歷史的方式取消選取。回傳有沒有做事。
    pub fn clear_selection(&mut self) -> bool {
        let had_marks = !self.marks.is_empty();
        self.marks.clear();
        let deselected = self.doc.deselect();
        had_marks || deselected
    }

    /// 剛取消選取時選回上一個選取。
    fn reselect_last(&mut self) -> bool {
        if self.selection().is_some() {
            return false;
        }
        match self.last_selected.filter(|&l| self.doc.tree().contains(l)) {
            Some(l) => {
                self.select(Some(l));
                true
            }
            None => false,
        }
    }

    fn drawn_siblings(&self, n: NodeId) -> Vec<NodeId> {
        let parent = self.doc.tree().parent(n).unwrap_or(ROOT);
        self.doc
            .tree()
            .children(parent)
            .iter()
            .copied()
            .filter(|&c| self.is_drawn(c))
            .collect()
    }

    /// 畫在圖上、和 `n` 同一層（深度相同）的節點，由上往下；可以跨父節點。
    fn drawn_same_level(&self, n: NodeId) -> Vec<NodeId> {
        let tree = self.doc.tree();
        let depth = tree.depth(n);
        let mut drawn = self.layout.drawn_nodes();
        drawn.retain(|&m| tree.depth(m) == depth);
        drawn
    }

    /// ↑ ↓ Home End（不按修飾鍵）。
    pub fn nav(&mut self, key: Nav) {
        self.marks.clear();
        self.digit = None;
        let target = match key {
            Nav::Up | Nav::Down => {
                if self.reselect_last() {
                    return;
                }
                match self.selection().filter(|&s| self.is_drawn(s)) {
                    None => self.layout.drawn_nodes().first().copied(),
                    Some(s) => {
                        let same = self.drawn_same_level(s);
                        let i = same.iter().position(|&n| n == s).unwrap_or(0);
                        let j = if key == Nav::Up {
                            i.saturating_sub(1)
                        } else {
                            (i + 1).min(same.len() - 1)
                        };
                        Some(same[j])
                    }
                }
            }
            Nav::Home | Nav::End => {
                let Some(s) = self.selection().filter(|&s| self.is_drawn(s)) else {
                    return;
                };
                let sibs = self.drawn_siblings(s);
                if key == Nav::Home {
                    sibs.first().copied()
                } else {
                    sibs.last().copied()
                }
            }
        };
        if let Some(t) = target {
            self.anchor = Some(t);
            self.select(Some(t));
        }
    }

    /// 鍵盤多選：Shift、Ctrl、Ctrl+Shift 加 ↑↓ Home End。
    /// ↑↓ 在同一層移動（可以跨父節點），Home End 只在兄弟之間。
    pub fn nav_mark(&mut self, key: Nav, ctrl: bool, shift: bool) {
        let Some(s) = self.selection().filter(|&s| self.is_drawn(s)) else {
            self.nav(key);
            return;
        };
        self.digit = None;
        let line = match key {
            Nav::Up | Nav::Down => self.drawn_same_level(s),
            Nav::Home | Nav::End => self.drawn_siblings(s),
        };
        let i = line.iter().position(|&n| n == s).unwrap_or(0);
        let j = match key {
            Nav::Up => i.saturating_sub(1),
            Nav::Down => (i + 1).min(line.len() - 1),
            Nav::Home => 0,
            Nav::End => line.len() - 1,
        };
        let target = line[j];
        let seed = self.seed_marks();
        if shift {
            // 錨點不在這一列時（例如 Ctrl+←→ 換過層）從選取節點重新開始，並記住它，
            // 連續按 Shift+↑↓ 才會一直延伸。
            let a = self
                .anchor
                .and_then(|a| line.iter().position(|&n| n == a))
                .unwrap_or(i);
            self.anchor = Some(line[a]);
            let range = line[a.min(j)..=a.max(j)].iter().copied();
            self.marks = if ctrl {
                seed.into_iter().chain(range).collect()
            } else {
                range.collect()
            };
        } else if self.marks.is_empty() {
            self.marks = seed.into_iter().collect();
        }
        self.select(Some(target));
    }

    /// ←→ 移動前處理多選：按住 Ctrl 而且選取畫在圖上時保留多選（沒有就設成 SeedMarks），
    /// 否則清除。
    fn prepare_marks(&mut self, ctrl: bool) {
        if !ctrl || !self.selection().is_some_and(|s| self.is_drawn(s)) {
            self.marks.clear();
        } else if self.marks.is_empty() {
            self.marks = self.seed_marks().into_iter().collect();
        }
    }

    /// ← 退回父層。`ctrl`：只移動選取，保留多選與錨點。
    pub fn nav_left(&mut self, ctrl: bool) {
        self.prepare_marks(ctrl);
        self.digit = None;
        if self.reselect_last() {
            return;
        }
        if let Some(s) = self.selection() {
            let p = self.doc.tree().parent(s).unwrap_or(ROOT);
            if p != ROOT {
                if !ctrl {
                    self.anchor = Some(p);
                }
                self.select(Some(p));
            }
        }
    }

    /// → 前進：沿路徑記憶回到上次的子節點。回傳 true 表示展開了節點，
    /// 需要先重新排版再呼叫 `forward_from`。`ctrl`：只移動選取，保留多選與錨點。
    pub fn nav_right(&mut self, ctrl: bool) -> bool {
        self.prepare_marks(ctrl);
        self.digit = None;
        if self.reselect_last() {
            return false;
        }
        let Some(s) = self.selection() else {
            if let Some(c) = self.doc.last_child_of(ROOT) {
                self.select(Some(c));
            }
            return false;
        };
        let tree = self.doc.tree();
        if tree.has_children(s) && !self.is_expanded(s) && self.is_drawn(s) {
            self.expanded.insert(s);
            return true;
        }
        self.forward_from(s, ctrl);
        false
    }

    /// 展開後的第二段：沒有子節點畫在圖上就停；否則依路徑記憶前進。
    pub fn forward_from(&mut self, s: NodeId, ctrl: bool) {
        let kids: Vec<NodeId> = self.doc.tree().children(s).to_vec();
        let drawn: Vec<NodeId> = kids.iter().copied().filter(|&c| self.is_drawn(c)).collect();
        if drawn.is_empty() {
            return;
        }
        let next = self.doc.last_child_of(s).unwrap_or(kids[0]);
        let next = if self.is_drawn(next) { next } else { drawn[0] };
        if !ctrl {
            self.anchor = Some(next);
        }
        self.select(Some(next));
    }

    /// Shift+→：選取的節點有子節點且收合中就展開，回傳 true；
    /// 回傳 false 時由呼叫端決定（已展開等同 →，沒有子節點不動）。
    pub fn expand_selected(&mut self) -> bool {
        let Some(s) = self.selection().filter(|&s| self.is_drawn(s)) else {
            return false;
        };
        if self.doc.tree().has_children(s) && !self.is_expanded(s) {
            self.set_expanded(s, true);
            return true;
        }
        false
    }

    /// Shift+←：選取的節點有子節點且展開中就收合，回傳 true；否則回傳 false，由呼叫端當成 ←。
    pub fn collapse_selected(&mut self) -> bool {
        let Some(s) = self.selection() else {
            return false;
        };
        if self.doc.tree().has_children(s) && self.is_expanded(s) {
            self.set_expanded(s, false);
            return true;
        }
        false
    }

    pub fn reset_digits(&mut self) {
        self.digit = None;
    }

    /// 數字跳轉（§8.2）。只在顯示編號時有效。
    pub fn digit(&mut self, d: char) -> bool {
        if !self.show_index {
            return false;
        }
        let sel = self.selection();
        if self.digit.as_ref().is_some_and(|(_, n)| Some(*n) != sel) {
            self.digit = None;
        }
        let candidates = match sel {
            Some(s) => self.drawn_siblings(s),
            None => self
                .doc
                .tree()
                .children(ROOT)
                .iter()
                .copied()
                .filter(|&c| self.is_drawn(c))
                .collect(),
        };
        let find = |text: &str| -> Option<NodeId> {
            let n: usize = text.parse().ok()?;
            candidates
                .iter()
                .copied()
                .find(|&c| self.doc.tree().sibling_number(c) == n)
        };
        let buffered = self.digit.as_ref().map(|(b, _)| format!("{b}{d}"));
        let hit = buffered
            .and_then(|b| find(&b).map(|n| (b, n)))
            .or_else(|| find(&d.to_string()).map(|n| (d.to_string(), n)));
        match hit {
            Some((text, n)) => {
                self.marks.clear();
                self.anchor = Some(n);
                self.select(Some(n));
                self.digit = Some((text, n));
                true
            }
            None => {
                self.digit = None;
                false
            }
        }
    }

    // ---- 改樹之後 ----

    /// TreeEdited 的共同處理：多選規則（Group／CancelGroup 除外）、待剪下失效。
    pub fn on_tree_edited(&mut self, e: &TreeEdited) {
        self.cut = None;
        self.placeholder = None;
        self.after_select();
        if matches!(e.action, EditAction::Group | EditAction::CancelGroup) {
            return;
        }
        let tree = self.doc.tree();
        if e.nodes.len() > 1 && e.nodes.iter().all(|&n| tree.contains(n)) {
            self.marks = e.nodes.iter().copied().collect();
        } else {
            self.marks.clear();
        }
    }

    // ---- 剪下、貼上 ----

    /// 待剪下是否仍有效；失效時清掉。
    pub fn cut_valid(&mut self, clipboard_text: Option<&str>) -> bool {
        let ok = self.cut.as_ref().is_some_and(|c| {
            clipboard_text == Some(c.clip_text.as_str())
                && c.nodes.iter().all(|&n| self.doc.tree().contains(n))
        });
        if !ok {
            self.cut = None;
        }
        ok
    }

    pub fn in_cut_subtree(&self, n: NodeId) -> bool {
        self.cut.as_ref().is_some_and(|c| {
            c.nodes
                .iter()
                .any(|&m| m == n || self.doc.tree().is_descendant_of(n, m))
        })
    }

    /// 貼上的位置：(父節點, 位置)。
    pub fn paste_target(&self, mode: PasteMode) -> Option<(NodeId, usize)> {
        let tree = self.doc.tree();
        let tops = self.top_marks();
        let reference = match mode {
            PasteMode::After => tops.last().copied().or(self.selection()),
            PasteMode::Before => tops.first().copied().or(self.selection()),
            PasteMode::Child | PasteMode::ChildFirst => {
                let t = if self.marks.is_empty() {
                    self.selection()?
                } else if self.marks.len() == 1 {
                    tops[0]
                } else {
                    return None;
                };
                return Some((t, mode.child_position(tree, t)?));
            }
        };
        match reference {
            Some(r) => {
                let p = tree.parent(r)?;
                let n = tree.sibling_number(r);
                Some((p, if mode == PasteMode::After { n } else { n - 1 }))
            }
            None => Some((ROOT, tree.children(ROOT).len())),
        }
    }

    /// 調整兄弟順序的搬移：(要搬的節點, 父節點, 插入位置)。
    /// 對象是 EditTargets 的頂層節點，必須同一個父節點；已經到頭時回傳 None。
    pub fn reorder_target(&self, how: Reorder) -> Option<(Vec<NodeId>, NodeId, usize)> {
        let tree = self.doc.tree();
        let mut tops = tree.top_level(&self.edit_targets());
        let parent = tree.parent(*tops.first()?)?;
        if tops.iter().any(|&t| tree.parent(t) != Some(parent)) {
            return None;
        }
        tops.sort_by_key(|&t| tree.sibling_number(t));
        let first = tree.sibling_number(tops[0]) - 1;
        let last = tree.sibling_number(*tops.last()?) - 1;
        let len = tree.children(parent).len();
        let contiguous = last - first + 1 == tops.len();
        let position = match how {
            Reorder::Up if first > 0 => first - 1,
            Reorder::Up if !contiguous => 0,
            Reorder::Down if last + 1 < len => last + 2,
            Reorder::Down if !contiguous => len,
            Reorder::Top => 0,
            Reorder::Bottom => len,
            _ => return None,
        };
        Some((tops, parent, position))
    }

    // ---- 拖曳（§8.5）----

    /// 按住 `held` 拖曳時帶走的節點：它自己，加上同樣被多選的兄弟；依兄弟順序。
    pub fn drag_nodes(&self, held: NodeId) -> Vec<NodeId> {
        if !self.is_marked(held) {
            return vec![held];
        }
        let tree = self.doc.tree();
        tree.children(tree.parent(held).unwrap_or(ROOT))
            .iter()
            .copied()
            .filter(|&n| self.is_marked(n))
            .collect()
    }

    /// 離 (x, y) 最近的有效落點（圖座標）。無效的是：在被拖的子樹裡，或搬了等於沒動。
    pub fn nearest_drop(&self, x: f32, y: f32, moving: &[NodeId], copy: bool) -> Option<DropPoint> {
        let tree = self.doc.tree();
        let scale = self.layout.scale;
        let h = self.layout.line_box_h * scale;
        let gap = (h * 0.1).min(2.0 * scale).max(1.0);
        let mut points = Vec::new();
        let mut parents = vec![ROOT];
        while let Some(parent) = parents.pop() {
            let mut add = |position: usize, x: f32, y: f32| {
                points.push(DropPoint {
                    parent,
                    position,
                    x,
                    y,
                    dia: (h * 0.7).clamp(10.0, 18.0),
                    range: (h * 1.5).max(16.0),
                });
            };
            let kids = tree.children(parent);
            if let Some(b) = self.layout.box_of(parent) {
                add(
                    kids.len(),
                    b.rect.right() + gap + h / 2.0,
                    b.rect.center_y(),
                );
            }
            // 上、下的圓心在方塊邊緣上：不同父節點的方塊可能上下緊鄰，再往外就會越過對方。
            // 相鄰兄弟之間只有一個落點，放在兩者中間。
            let mut above: Option<(usize, layout::Rect)> = None;
            for (i, &k) in kids.iter().enumerate() {
                let Some(b) = self.layout.box_of(k) else {
                    continue;
                };
                // 搬移時被拖的節點已經離開；複製時還在原位，但不能放進自己的子樹。
                let dragged = moving.contains(&k);
                if dragged && !copy {
                    continue;
                }
                let r = b.rect;
                let cx = r.x + r.w / 2.0;
                match above {
                    Some((j, a)) => add(j + 1, cx, (a.bottom() + r.y) / 2.0),
                    None => add(i, cx, r.y),
                }
                above = Some((i, r));
                if !dragged {
                    parents.push(k);
                }
            }
            if let Some((j, a)) = above {
                add(j + 1, a.x + a.w / 2.0, a.bottom());
            }
        }
        points.sort_by(|a, b| a.distance_to(x, y).total_cmp(&b.distance_to(x, y)));
        points.into_iter().find(|p| {
            copy || self
                .doc
                .move_target(moving, p.parent, p.position)
                .is_some_and(|(_, _, noop)| !noop)
        })
    }

    /// 把拖曳的節點放到 `to`；沒有改變時回傳 None，否則回傳複製出來的 uid 對照（搬移時是空的）。
    /// 不改變任何節點的展開狀態，只有原本沒有子節點的目標會展開；放進摺疊的目標時改選目標。
    pub fn drop_nodes(
        &mut self,
        moving: &[NodeId],
        held: NodeId,
        to: &DropPoint,
        copy: bool,
    ) -> Option<Vec<(Uid, Uid)>> {
        let tree = self.doc.tree();
        let folded =
            to.parent != ROOT && tree.has_children(to.parent) && !self.is_expanded(to.parent);
        let (edited, uids) = if copy {
            let open: HashSet<Uid> = moving
                .iter()
                .flat_map(|&n| std::iter::once(n).chain(tree.descendants(n)))
                .filter(|&n| self.is_expanded(n))
                .filter_map(|n| tree.uid(n))
                .collect();
            let (snaps, primary) = (tree.snapshots(moving), tree.uid(held));
            let (e, uids) = self.doc.paste(to.parent, to.position, &snaps, primary)?;
            // 複本沿用來源的展開狀態。
            let open: HashSet<Uid> = uids
                .iter()
                .filter(|(src, _)| open.contains(src))
                .map(|&(_, new)| new)
                .collect();
            let tree = self.doc.tree();
            let copies: Vec<NodeId> = e
                .nodes
                .iter()
                .flat_map(|&n| std::iter::once(n).chain(tree.descendants(n)))
                .filter(|&n| tree.uid(n).is_some_and(|u| open.contains(&u)))
                .collect();
            for n in copies {
                self.set_expanded(n, true);
            }
            (e, uids)
        } else {
            let e = self
                .doc
                .move_nodes(moving, to.parent, to.position, Some(held))?;
            (e, Vec::new())
        };
        self.on_tree_edited(&edited);
        if folded {
            self.marks.clear();
            self.select(Some(to.parent));
            self.set_expanded(to.parent, false);
        }
        Some(uids)
    }

    // ---- 新增圓標（§8.9）----

    /// `node` 的三個新增圓標。上、下放在方塊外的列距中間而不壓在邊緣上，才不會蓋住名稱。
    pub fn add_marks(&self, node: NodeId) -> Option<[AddMark; 3]> {
        let l = &self.layout;
        let h = l.line_box_h * l.scale;
        let r = l.box_of(node).filter(|_| h >= ADD_MIN_BOX_H)?.rect;
        let dia = (h * 0.5).min(18.0);
        let out = layout::ROW_GAP / 2.0 * l.scale;
        let mid = r.x + r.w / 2.0;
        let mark = |side, x, y| AddMark { side, x, y, dia };
        Some([
            mark(AddSide::Before, mid, r.y - out),
            mark(AddSide::Child, r.right() + out + h / 2.0, r.center_y()),
            mark(AddSide::After, mid, r.bottom() + out),
        ])
    }

    /// 游標在 (x, y) 時該浮現圓標的節點：離游標最近而且夠近的那一個。
    /// 還指著 `current` 的圓標時不換節點，否則往圓標移動的途中會被隔壁的節點搶走。
    pub fn add_hint(&self, x: f32, y: f32, current: Option<NodeId>) -> Option<AddHint> {
        let hot = |n: NodeId| {
            let marks = self.add_marks(n)?;
            marks.iter().find(|m| m.reached(x, y)).map(|m| m.side)
        };
        if let Some((node, side)) = current.and_then(|n| Some((n, hot(n)?))) {
            return Some(AddHint {
                node,
                hot: Some(side),
            });
        }
        let l = &self.layout;
        let range = (l.line_box_h * l.scale * 1.5).max(16.0);
        let away = |r: &layout::Rect| {
            let dx = (r.x - x).max(x - r.right()).max(0.0);
            let dy = (r.y - y).max(y - r.bottom()).max(0.0);
            dx.hypot(dy)
        };
        let (node, _) = l
            .boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal)
            .filter_map(|b| Some((b.node?, away(&b.rect))))
            .filter(|&(_, d)| d <= range)
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        self.add_marks(node)?;
        Some(AddHint {
            node,
            hot: hot(node),
        })
    }

    // ---- 縮放 ----

    pub fn zoom_in_value(&self) -> f32 {
        ZOOM_STEPS
            .iter()
            .copied()
            .find(|&z| z > self.zoom_percent + 0.01)
            .unwrap_or(500.0)
    }

    pub fn zoom_out_value(&self) -> f32 {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&z| z < self.zoom_percent - 0.01)
            .unwrap_or(20.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::UNTITLED;
    use crate::tree::Tree;

    fn measure(s: &str) -> f32 {
        s.chars().count() as f32 * 8.0
    }

    /// §14.5 的測試樹：Root 與 Item 03 展開，Root 被選取。
    fn map() -> (MindMap, [NodeId; 6]) {
        let mut t = Tree::new();
        let i1 = t.add_path(&["Root", "Item 01"]).unwrap();
        let i2 = t.add_path(&["Root", "Item 02"]).unwrap();
        let i4 = t.add_path(&["Root", "Item 03", "Item 04"]).unwrap();
        let i5 = t.add_path(&["Root", "Item 03", "Item 05"]).unwrap();
        let root = t.parent(i1).unwrap();
        let i3 = t.parent(i4).unwrap();
        let mut m = MindMap::new(Document::from_tree(t, None, UNTITLED.into(), None));
        m.set_expanded(root, true);
        m.set_expanded(i3, true);
        m.select(Some(root));
        relayout(&mut m);
        (m, [root, i1, i2, i3, i4, i5])
    }

    fn relayout(m: &mut MindMap) {
        m.relayout(&mut |s| measure(s), 14.67);
    }

    #[test]
    fn selection_and_marks_are_independent() {
        let (mut m, [root, i1, i2, ..]) = map();
        m.select(Some(i1));
        m.toggle_mark(i2);
        // SeedMarks 從選取開始：i1 + i2。
        assert_eq!(m.marks(), [i1, i2]);
        assert_eq!(m.selection(), Some(i1));
        m.toggle_mark(i1);
        assert_eq!(m.marks(), [i2]);
        assert_eq!(m.selection(), Some(i1));
        // 取消時連同子孫。
        m.toggle_mark(root);
        assert_eq!(m.marks(), [root, i2]);
        m.toggle_mark(root);
        assert_eq!(m.marks(), Vec::<NodeId>::new());
    }

    #[test]
    fn left_then_right_returns_to_last_child() {
        let (mut m, [root, _, _, i3, _, i5]) = map();
        m.select(Some(i5));
        m.nav_left(false);
        assert_eq!(m.selection(), Some(i3));
        m.nav_left(false);
        assert_eq!(m.selection(), Some(root));
        assert!(!m.nav_right(false));
        assert_eq!(m.selection(), Some(i3));
        m.nav_right(false);
        assert_eq!(m.selection(), Some(i5));
    }

    #[test]
    fn right_expands_collapsed_node_first() {
        let (mut m, [_, _, _, i3, i4, _]) = map();
        m.set_expanded(i3, false);
        relayout(&mut m);
        m.select(Some(i3));
        assert!(m.nav_right(false));
        relayout(&mut m);
        m.forward_from(i3, false);
        assert_eq!(m.selection(), Some(i4));
    }

    #[test]
    fn up_down_moves_across_parents_at_same_depth() {
        let (mut m, [_, _, i2, i3, i4, _]) = map();
        m.select(Some(i2));
        m.nav(Nav::Down);
        assert_eq!(m.selection(), Some(i3));
        m.select(Some(i4));
        m.nav(Nav::Up);
        assert_eq!(m.selection(), Some(i4));
    }

    #[test]
    fn deselect_then_arrow_reselects() {
        let (mut m, [_, i1, ..]) = map();
        m.click_node(i1);
        assert!(m.clear_selection());
        assert_eq!(m.selection(), None);
        m.nav(Nav::Down);
        assert_eq!(m.selection(), Some(i1));
    }

    #[test]
    fn digit_jump_uses_buffer() {
        let mut t = Tree::new();
        for i in 1..=12 {
            t.add_path(&[format!("n{i}")]);
        }
        let mut m = MindMap::new(Document::from_tree(t, None, UNTITLED.into(), None));
        relayout(&mut m);
        assert!(!m.digit('3'));
        m.show_index = true;
        relayout(&mut m);
        assert!(m.digit('1'));
        assert_eq!(m.doc.tree().name(m.selection().unwrap()), "n1");
        assert!(m.digit('2'));
        assert_eq!(m.doc.tree().name(m.selection().unwrap()), "n12");
        // "122" 不存在，改用 "2"。
        assert!(m.digit('2'));
        assert_eq!(m.doc.tree().name(m.selection().unwrap()), "n2");
        assert!(!m.digit('0'));
    }

    #[test]
    fn shift_range_marks_siblings() {
        let (mut m, [_, i1, i2, i3, ..]) = map();
        m.click_node(i1);
        m.nav_mark(Nav::Down, false, true);
        m.nav_mark(Nav::Down, false, true);
        assert_eq!(m.marks(), [i1, i2, i3]);
        assert_eq!(m.selection(), Some(i3));
        assert_eq!(m.anchor, Some(i1));
    }

    /// A(a1, a2)、B(b1, b2) 全部展開。
    fn two_parents() -> (MindMap, [NodeId; 6]) {
        let mut t = Tree::new();
        let a1 = t.add_path(&["A", "a1"]).unwrap();
        let a2 = t.add_path(&["A", "a2"]).unwrap();
        let b1 = t.add_path(&["B", "b1"]).unwrap();
        let b2 = t.add_path(&["B", "b2"]).unwrap();
        let (a, b) = (t.parent(a1).unwrap(), t.parent(b1).unwrap());
        let mut m = MindMap::new(Document::from_tree(t, None, UNTITLED.into(), None));
        m.set_expanded(a, true);
        m.set_expanded(b, true);
        relayout(&mut m);
        (m, [a, a1, a2, b, b1, b2])
    }

    #[test]
    fn shift_range_crosses_parents_but_home_end_does_not() {
        let (mut m, [_, a1, a2, _, b1, b2]) = two_parents();
        m.click_node(a2);
        m.nav_mark(Nav::Down, false, true);
        m.nav_mark(Nav::Down, false, true);
        assert_eq!(m.marks(), [a2, b1, b2]);
        assert_eq!(m.anchor, Some(a2));
        m.nav_mark(Nav::Up, false, true);
        assert_eq!(m.marks(), [a2, b1]);
        // Home、End 只在兄弟之間。
        m.click_node(a2);
        m.nav_mark(Nav::End, false, true);
        assert_eq!(m.marks(), [a2]);
        m.nav_mark(Nav::Home, false, true);
        assert_eq!(m.marks(), [a1, a2]);
    }

    #[test]
    fn ctrl_arrows_move_focus_and_keep_marks() {
        let (mut m, [a, _, a2, b, b1, b2]) = two_parents();
        m.click_node(a2);
        m.nav_mark(Nav::Down, true, false);
        assert_eq!((m.selection(), m.marks()), (Some(b1), vec![a2]));
        m.toggle_mark(b1);
        m.nav_left(true);
        assert_eq!((m.selection(), m.marks()), (Some(b), vec![a2, b1]));
        assert_eq!(m.anchor, Some(b1));
        m.nav_mark(Nav::Up, true, false);
        assert_eq!((m.selection(), m.marks()), (Some(a), vec![a2, b1]));
        // 收合中的節點先展開再前進，多選不變。
        m.set_expanded(b, false);
        m.click_node(b);
        relayout(&mut m);
        assert!(m.nav_right(true));
        relayout(&mut m);
        m.forward_from(b, true);
        assert_eq!((m.selection(), m.marks()), (Some(b1), vec![b]));
        // 錨點在別層：Shift 從選取節點重新開始，並能連續延伸。
        m.nav_mark(Nav::Up, false, true);
        assert_eq!((m.marks(), m.anchor), (vec![a2, b1], Some(b1)));
        m.nav_mark(Nav::Down, false, true);
        m.nav_mark(Nav::Down, false, true);
        assert_eq!(m.marks(), [b1, b2]);
        // 不按 Ctrl 照舊清除多選。
        m.nav_left(false);
        assert!(m.marks().is_empty());
    }

    #[test]
    fn tree_edited_marks_rule_skips_group() {
        let (mut m, [_, i1, i2, ..]) = map();
        m.set_marks([i1, i2]);
        let e = m.doc.group(&[i1, i2], "New Group").unwrap().unwrap();
        m.clear_marks();
        m.on_tree_edited(&e);
        assert!(m.marks().is_empty());
        let e = m.doc.undo().unwrap();
        m.on_tree_edited(&e);
        relayout(&mut m);
        assert_eq!(m.marks(), [i1, i2]);
    }

    #[test]
    fn cut_is_invalidated_by_clipboard_or_edit() {
        let (mut m, [root, i1, ..]) = map();
        m.cut = Some(PendingCut {
            nodes: vec![i1],
            clip_text: "x".into(),
        });
        assert!(m.cut_valid(Some("x")));
        assert!(!m.cut_valid(Some("y")));
        m.cut = Some(PendingCut {
            nodes: vec![i1],
            clip_text: "x".into(),
        });
        let e = m.doc.insert(root, 0, "new").unwrap();
        m.on_tree_edited(&e);
        assert!(!m.cut_valid(Some("x")));
    }

    #[test]
    fn reorder_siblings() {
        let (mut m, [root, i1, i2, i3, _, _]) = map();
        let order = |m: &MindMap| m.doc.tree().children(root).to_vec();
        let apply = |m: &mut MindMap, how| {
            let (nodes, parent, pos) = m.reorder_target(how).unwrap();
            m.doc.move_nodes(&nodes, parent, pos, None).unwrap();
        };
        m.select(Some(i1));
        assert_eq!(m.reorder_target(Reorder::Up), None);
        assert_eq!(m.reorder_target(Reorder::Top), Some((vec![i1], root, 0)));
        apply(&mut m, Reorder::Down);
        assert_eq!(order(&m), [i2, i1, i3]);
        apply(&mut m, Reorder::Bottom);
        assert_eq!(order(&m), [i2, i3, i1]);
        assert_eq!(m.reorder_target(Reorder::Down), None);
        apply(&mut m, Reorder::Up);
        assert_eq!(order(&m), [i2, i1, i3]);
        m.select(Some(i3));
        apply(&mut m, Reorder::Top);
        assert_eq!(order(&m), [i3, i2, i1]);
        // 多選的兄弟一起搬，不相鄰的先併在一起。
        m.set_marks([i3, i1]);
        apply(&mut m, Reorder::Up);
        assert_eq!(order(&m), [i3, i1, i2]);
        assert_eq!(m.reorder_target(Reorder::Up), None);
    }

    #[test]
    fn paste_targets() {
        let (mut m, [root, i1, _, i3, i4, _]) = map();
        m.select(Some(i4));
        assert_eq!(m.paste_target(PasteMode::After), Some((i3, 1)));
        assert_eq!(m.paste_target(PasteMode::Before), Some((i3, 0)));
        assert_eq!(m.paste_target(PasteMode::Child), Some((i4, 0)));
        assert_eq!(m.paste_target(PasteMode::ChildFirst), Some((i4, 0)));
        m.select(Some(i3));
        assert_eq!(m.paste_target(PasteMode::Child), Some((i3, 2)));
        assert_eq!(m.paste_target(PasteMode::ChildFirst), Some((i3, 0)));
        m.set_marks([i1]);
        assert_eq!(m.paste_target(PasteMode::After), Some((root, 1)));
        m.clear_marks();
        m.doc.deselect();
        assert_eq!(m.paste_target(PasteMode::After), Some((ROOT, 1)));
    }

    /// 需求討論用的樹：Root ─ A、B、C ─（D ─ F ─ G、H）、E，全部展開。
    fn drag_map() -> (MindMap, [NodeId; 8]) {
        let mut t = Tree::new();
        let a = t.add_path(&["Root", "A"]).unwrap();
        let b = t.add_path(&["Root", "B"]).unwrap();
        let g = t.add_path(&["Root", "C", "D", "F", "G"]).unwrap();
        let h = t.add_path(&["Root", "C", "D", "F", "H"]).unwrap();
        let e = t.add_path(&["Root", "C", "E"]).unwrap();
        let f = t.parent(g).unwrap();
        let d = t.parent(f).unwrap();
        let c = t.parent(d).unwrap();
        let root = t.parent(a).unwrap();
        let mut m = MindMap::new(Document::from_tree(t, None, UNTITLED.into(), None));
        m.expand_all(&[root], true);
        m.select(Some(root));
        relayout(&mut m);
        (m, [a, b, c, d, e, f, g, h])
    }

    fn at(m: &MindMap, x: f32, y: f32, moving: &[NodeId], copy: bool) -> (NodeId, usize) {
        let p = m.nearest_drop(x, y, moving, copy).unwrap();
        (p.parent, p.position)
    }

    #[test]
    fn drag_takes_held_and_marked_siblings() {
        let (mut m, [_, b, c, d, e, _, g, _]) = drag_map();
        m.set_marks([c, d, g, e]);
        assert_eq!(m.drag_nodes(d), [d, e]);
        assert_eq!(m.drag_nodes(e), [d, e]);
        assert_eq!(m.drag_nodes(g), [g]);
        assert_eq!(m.drag_nodes(c), [c]);
        // 沒被選取的節點只帶走自己；不同父節點的不跟著走。
        assert_eq!(m.drag_nodes(b), [b]);
        m.set_marks([b, d]);
        assert_eq!(m.drag_nodes(d), [d]);
    }

    #[test]
    fn nearest_drop_points() {
        let (m, [a, b, c, d, _, f, ..]) = drag_map();
        let root = m.doc.tree().parent(a).unwrap();
        let r = |n: NodeId| m.layout.box_of(n).unwrap().rect;
        let mid = |n: NodeId| r(n).x + r(n).w / 2.0;
        // 上、下、右。
        assert_eq!(at(&m, mid(a), r(a).y, &[d], false), (root, 0));
        assert_eq!(
            at(&m, r(a).right() + 12.0, r(a).center_y(), &[d], false),
            (a, 0)
        );
        // A 的下面和 B 的上面是同一點。
        let below = m.nearest_drop(mid(a), r(a).bottom(), &[d], false).unwrap();
        let above = m.nearest_drop(mid(b), r(b).y, &[d], false).unwrap();
        assert_eq!(below, above);
        assert_eq!((below.parent, below.position), (root, 1));
        // 離圓心夠近才接得上。
        assert!(below.reached(below.x, below.y + below.range - 0.1));
        assert!(!below.reached(below.x, below.y + below.range + 0.1));
        // 在 D 自己的位置上：不會給出原位、也不會給出自己的子樹。
        for n in [d, f] {
            let p = m
                .nearest_drop(mid(n), r(n).center_y(), &[d], false)
                .unwrap();
            assert!(p.parent != d && !m.doc.tree().is_descendant_of(p.parent, d));
            assert!(!(p.parent == c && p.position < 2));
        }
        // 複製可以放在原位旁邊，仍然不能放進自己。
        assert_eq!(at(&m, mid(d), r(d).y, &[d], true), (c, 0));
        let p = m
            .nearest_drop(r(d).right() + 12.0, r(d).center_y(), &[d], true)
            .unwrap();
        assert!(p.parent != d && !m.doc.tree().is_descendant_of(p.parent, d));
    }

    /// 上下緊鄰但父節點不同的方塊：下緣屬於上面那個，上緣屬於下面那個。
    #[test]
    fn cousins_do_not_steal_each_others_drop_points() {
        let mut t = Tree::new();
        let p1 = t.add_path(&["R", "P1", "x"]).unwrap();
        let p2 = t.add_path(&["R", "P2", "y"]).unwrap();
        let z = t.add_path(&["R", "Z"]).unwrap();
        let (a, b) = (t.parent(p1).unwrap(), t.parent(p2).unwrap());
        let root = t.parent(z).unwrap();
        let mut m = MindMap::new(Document::from_tree(t, None, UNTITLED.into(), None));
        m.expand_all(&[root], true);
        relayout(&mut m);
        let (x, y) = (
            m.layout.box_of(p1).unwrap().rect,
            m.layout.box_of(p2).unwrap().rect,
        );
        let mid = x.x + x.w / 2.0;
        assert_eq!(at(&m, mid, x.bottom(), &[z], false), (a, 1));
        assert_eq!(at(&m, mid, y.y, &[z], false), (b, 0));
    }

    #[test]
    fn add_hint_follows_the_nearest_node() {
        let (m, [a, b, ..]) = drag_map();
        let r = |n: NodeId| m.layout.box_of(n).unwrap().rect;
        let hint = |x: f32, y: f32, current| m.add_hint(x, y, current).map(|h| (h.node, h.hot));
        // 節點中央只浮現圓標，不指著任何一個，照樣可以點選節點。
        let (cx, cy) = (r(a).x + r(a).w / 2.0, r(a).center_y());
        assert_eq!(hint(cx, cy, None), Some((a, None)));
        for mark in m.add_marks(a).unwrap() {
            assert_eq!(hint(mark.x, mark.y, Some(a)), Some((a, Some(mark.side))));
        }
        // A、B 之間的圓標在同一個位置：從哪個節點過去就屬於哪個節點。
        let below = m.add_marks(a).unwrap()[2];
        assert_eq!(
            hint(below.x, below.y + 1.0, Some(a)),
            Some((a, Some(AddSide::After)))
        );
        assert_eq!(
            hint(below.x, below.y + 1.0, Some(b)),
            Some((b, Some(AddSide::Before)))
        );
        // 離得太遠就不浮現。
        assert_eq!(hint(cx, r(a).y - 200.0, None), None);
    }

    #[test]
    fn add_marks_are_hidden_when_zoomed_far_out() {
        let (mut m, [a, ..]) = drag_map();
        for (zoom, shown) in [(33.0, false), (50.0, true), (200.0, true)] {
            m.zoom_percent = zoom;
            relayout(&mut m);
            assert_eq!(m.add_marks(a).is_some(), shown, "{zoom}%");
        }
    }

    #[test]
    fn drop_keeps_fold_state_and_selects() {
        let point = |parent, position| DropPoint {
            parent,
            position,
            x: 0.0,
            y: 0.0,
            dia: 0.0,
            range: 0.0,
        };
        // 目標原本沒有子節點：展開，選取搬過去的節點；其他節點（含自己）的狀態不變。
        let (mut m, [a, _, c, d, e, f, ..]) = drag_map();
        m.set_expanded(f, false);
        assert_eq!(
            m.drop_nodes(&[d, e], d, &point(a, 0), false),
            Some(Vec::new())
        );
        assert_eq!(m.doc.tree().children(a), [d, e]);
        assert!(m.is_expanded(a) && m.is_expanded(d) && !m.is_expanded(f));
        assert_eq!(m.selection(), Some(d));
        assert_eq!(m.mark_set(), &HashSet::from([d, e]));
        assert!(!m.doc.tree().has_children(c));

        // 目標是摺疊的：保持摺疊，改選目標。
        let (mut m, [_, b, c, ..]) = drag_map();
        m.set_expanded(c, false);
        relayout(&mut m);
        m.drop_nodes(&[b], b, &point(c, 2), false).unwrap();
        assert_eq!(m.doc.tree().parent(b), Some(c));
        assert!(!m.is_expanded(c));
        assert_eq!(m.selection(), Some(c));
        assert!(m.mark_set().is_empty());

        // 複製：來源不動，複本沿用展開狀態。
        let (mut m, [a, _, c, d, _, f, ..]) = drag_map();
        m.set_expanded(f, false);
        let uids = m.drop_nodes(&[d], d, &point(a, 0), true).unwrap();
        assert_eq!(uids.len(), 4);
        assert_eq!(m.doc.tree().parent(d), Some(c));
        let d2 = m.doc.tree().children(a)[0];
        let f2 = m.doc.tree().children(d2)[0];
        assert!(m.is_expanded(d2) && !m.is_expanded(f2));
        assert_eq!(m.selection(), Some(d2));

        // 沒有移動。
        assert_eq!(m.drop_nodes(&[d], d, &point(c, 0), false), None);
    }

    #[test]
    fn toggle_fold_expands_mixed_first() {
        let (mut m, [a, _, c, d, _, f, g, _]) = drag_map();
        // 單一節點來回切換；沒有子節點的不動。
        assert!(m.toggle_fold(&[c]) && !m.is_expanded(c));
        assert!(m.toggle_fold(&[c]) && m.is_expanded(c));
        assert!(!m.toggle_fold(&[a]) && !m.is_expanded(a));
        // 有展開也有收合（A 沒有子節點，不算收合）：先全部展開，再全部摺疊。
        m.set_expanded(f, false);
        assert!(m.toggle_fold(&[a, d, f]));
        assert!(m.is_expanded(d) && m.is_expanded(f));
        m.select(Some(g));
        assert!(m.toggle_fold(&[a, d, f]));
        assert!(!m.is_expanded(d) && !m.is_expanded(f) && m.is_expanded(c));
        // 選取的 G 被收進去：改選最外層收合的 D，而且 D 保持收合。
        assert_eq!(m.selection(), Some(d));
    }

    #[test]
    fn expanded_state_survives_save_and_open() {
        use crate::formats::native;
        let (mut m, [a, _, c, d, _, f, ..]) = drag_map();
        m.set_expanded(d, false);
        // 展開狀態的改變不算修改。
        assert!(!m.doc.dirty);
        // A 拿到子節點後又失去：留下的展開紀錄不寫出。
        m.expanded.insert(a);
        let text = native::write(m.doc.tree(), &m.expanded_uids());
        let (tree, open, _) = native::read(&text).unwrap();
        let mut back = MindMap::new(Document::from_tree(tree, None, UNTITLED.into(), None));
        back.expand_uids(&open);
        assert_eq!(back.expanded_uids(), m.expanded_uids());
        let find = |n: NodeId| {
            let t = back.doc.tree();
            t.descendants(ROOT)
                .into_iter()
                .find(|&x| t.uid(x) == m.doc.tree().uid(n))
                .unwrap()
        };
        assert!(back.is_expanded(find(c)) && !back.is_expanded(find(d)));
        // 收合的節點底下，展開狀態也留著。
        assert!(back.is_expanded(find(f)) && !back.is_expanded(find(a)));
    }

    #[test]
    fn hidden_selection_moves_to_visible_ancestor() {
        use crate::tree::TaskState;
        let (mut m, [root, _, _, i3, i4, i5]) = map();
        m.doc.toggle_kind(&[i3, i4, i5]).unwrap();
        m.select(Some(i5));
        m.task_filter.todo = false;
        relayout(&mut m);
        // i3、i4、i5 都是 To Do 而且底下沒有要顯示的節點：選取退到 Root。
        assert_eq!(m.selection(), Some(root));
        assert!(!m.is_drawn(i3));
        // 根節點本身被篩掉也仍然畫出來、可以選取。
        m.doc.toggle_kind(&[root]).unwrap();
        m.select(Some(root));
        relayout(&mut m);
        assert_eq!(m.doc.tree().task(root), Some(TaskState::ToDo));
        assert!(m.is_drawn(root) && m.selection() == Some(root));
        assert!(m.layout.box_of(root).unwrap().faded);
        // 匯出用的排版不套用篩選。
        let l = m.export_layout(&mut |s| measure(s), 14.67);
        assert!(l.is_drawn(i3));
    }
}
