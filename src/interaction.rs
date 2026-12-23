//! 畫布的互動規則（§6、§8.2、§8.4～§8.6），不碰 GPUI：雙軌選取、路徑記憶、數字跳轉、
//! 延遲剪下、拖曳插入區塊。GPUI 層只把事件翻成這裡的呼叫。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::document::{Document, EditAction, TreeEdited};
use crate::layout::{self, BoxKind, Layout, MovePreview, Rect, Reserve, TaskFilter};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    Before,
    After,
    Child,
}

/// 拖曳時目標節點旁的插入區塊。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub kind: ZoneKind,
    pub rect: Rect,
    pub parent: NodeId,
    pub position: usize,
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
    pub preview: Option<MovePreview>,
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
            preview: None,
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
        self.layout =
            Rc::new(self.compute_layout(self.preview.clone().as_ref(), measure, line_height));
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

    /// 匯出用的排版：不套用待辦篩選、沒有拖曳預覽。
    pub fn export_layout(
        &mut self,
        measure: &mut dyn FnMut(&str) -> f32,
        line_height: f32,
    ) -> Layout {
        let filter = std::mem::take(&mut self.task_filter);
        let out = self.compute_layout(None, measure, line_height);
        self.task_filter = filter;
        out
    }

    pub fn compute_layout(
        &mut self,
        preview: Option<&MovePreview>,
        measure: &mut dyn FnMut(&str) -> f32,
        line_height: f32,
    ) -> Layout {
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
            preview,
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

    // ---- 拖曳插入區塊（§8.5）----

    fn in_moving(&self, n: NodeId, moving: &[NodeId]) -> bool {
        moving
            .iter()
            .any(|&m| m == n || self.doc.tree().is_descendant_of(n, m))
    }

    /// 目標節點旁有效的插入區塊（以目前、沒有預覽的排版算）。
    pub fn zones(&self, target: NodeId, moving: &[NodeId], copy: bool) -> Vec<Zone> {
        let Some(b) = self.layout.box_of(target) else {
            return Vec::new();
        };
        let tree = self.doc.tree();
        let scale = self.layout.scale;
        let h = self.layout.line_box_h * scale;
        let gap = (h * 0.1).min(2.0 * scale).max(1.0);
        let r = b.rect;
        let parent = tree.parent(target).unwrap_or(ROOT);
        let sib = tree.sibling_number(target);
        let all = [
            Zone {
                kind: ZoneKind::Before,
                rect: Rect::new(r.x, r.y - gap - 0.75 * h, r.w, 0.75 * h),
                parent,
                position: sib - 1,
            },
            Zone {
                kind: ZoneKind::After,
                rect: Rect::new(r.x, r.bottom() + gap, r.w, 0.75 * h),
                parent,
                position: sib,
            },
            Zone {
                kind: ZoneKind::Child,
                rect: Rect::new(r.right() + gap, r.center_y() - h / 2.0, h, h),
                parent: target,
                position: tree.children(target).len(),
            },
        ];
        all.into_iter()
            .filter(|z| z.parent == ROOT || !self.in_moving(z.parent, moving))
            .filter(|z| {
                copy || self
                    .doc
                    .move_target(moving, z.parent, z.position)
                    .is_some_and(|(_, _, noop)| !noop)
            })
            .collect()
    }

    /// 找目標節點：先黏住上一個，否則找最近而且有有效區塊的候選。
    pub fn drop_target(
        &self,
        x: f32,
        y: f32,
        moving: &[NodeId],
        copy: bool,
        previous: Option<NodeId>,
    ) -> Option<(NodeId, Vec<Zone>)> {
        let candidate = |n: NodeId| copy || !self.in_moving(n, moving);
        if let Some(p) = previous.filter(|&p| self.is_drawn(p) && candidate(p)) {
            let zones = self.zones(p, moving, copy);
            if zones.iter().any(|z| z.rect.contains(x, y)) {
                return Some((p, zones));
            }
        }
        let mut list: Vec<(f32, NodeId)> = self
            .layout
            .boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal)
            .filter_map(|b| b.node.map(|n| (b.rect.distance_to(x, y), n)))
            .filter(|&(_, n)| candidate(n))
            .collect();
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        list.into_iter().find_map(|(_, n)| {
            let zones = self.zones(n, moving, copy);
            (!zones.is_empty()).then_some((n, zones))
        })
    }

    /// 由目前顯示的區塊算出預留方向。
    pub fn reserve_for(zones: &[Zone]) -> Reserve {
        Reserve {
            above: zones.iter().any(|z| z.kind == ZoneKind::Before),
            below: zones.iter().any(|z| z.kind == ZoneKind::After),
            right: zones.iter().any(|z| z.kind == ZoneKind::Child),
        }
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

    #[test]
    fn drop_zones_three_ways_and_validity() {
        let (m, [root, i1, i2, i3, i4, _]) = map();
        let zones = m.zones(i4, &[i2], false);
        let kinds: Vec<ZoneKind> = zones.iter().map(|z| z.kind).collect();
        assert_eq!(kinds, [ZoneKind::Before, ZoneKind::After, ZoneKind::Child]);
        let child = zones.iter().find(|z| z.kind == ZoneKind::Child).unwrap();
        assert_eq!((child.parent, child.position), (i4, 0));
        // 原地不動的區塊不出現：i2 前面、i1 後面都是 i2 自己的位置。
        assert!(
            m.zones(i1, &[i2], false)
                .iter()
                .all(|z| z.kind != ZoneKind::After)
        );
        assert!(
            m.zones(i3, &[i2], false)
                .iter()
                .all(|z| z.kind != ZoneKind::Before)
        );
        // 複製模式可以原地。
        assert_eq!(m.zones(i1, &[i2], true).len(), 3);
        // 不可以拖進自己的子樹。
        let (_, zs) = m.drop_target(0.0, 0.0, &[i3], false, None).unwrap();
        assert!(zs.iter().all(|z| z.parent != i3));
        let b = m.layout.box_of(i4).unwrap().rect;
        let (t, zs) = m
            .drop_target(b.right() + 5.0, b.center_y(), &[i2], false, None)
            .unwrap();
        assert_eq!(t, i4);
        assert!(
            zs.iter().any(
                |z| z.kind == ZoneKind::Child && z.rect.contains(b.right() + 5.0, b.center_y())
            )
        );
        let _ = root;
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
