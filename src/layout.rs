//! 排版（§7）：不碰 GPUI 的純函式。樹 + 顯示選項 → 每個方塊的位置與樣式。

use std::collections::{HashMap, HashSet};

use unicode_segmentation::UnicodeSegmentation;

use crate::tree::{NodeId, ROOT, TaskState, Tree};

pub const MARGIN: f32 = 12.0;
pub const PADDING_X: f32 = 8.0;
pub const PADDING_Y: f32 = 3.0;
pub const NUMBER_GAP: f32 = 4.0;
pub const ROW_GAP: f32 = 6.0;
pub const MIN_LEVEL_GAP: f32 = 40.0;
pub const MAX_NAME_WIDTH: f32 = 300.0;
pub const DOC_ICON_WIDTH: f32 = 7.0;
pub const DOC_ICON_HEIGHT: f32 = 9.0;
pub const DOC_ICON_GAP: f32 = 4.0;
pub const PLACEHOLDER_NAME_LINES: f32 = 4.0;
pub const MAX_BITMAP_SIDE: f32 = 16000.0;
pub const EXPANDER_SIZE: f32 = 9.0;
pub const EXPANDER_GAP: f32 = 6.0;
pub const EXPANDER_RIGHT: f32 = 5.0;
pub const EXPANDER_HIT_MARGIN: f32 = 2.0;
pub const DROP_ZONE_CLEARANCE: f32 = 8.0;
/// TaskNode 勾選框（參考 CascadeCheckBox 的 13×13）。
pub const CHECK_SIZE: f32 = 13.0;
pub const CHECK_GAP: f32 = 4.0;

/// 檢視 > 待辦：要顯示哪些狀態的 TaskNode。只記在畫面上，不存進檔案。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskFilter {
    pub todo: bool,
    pub ongoing: bool,
    pub done: bool,
}

impl Default for TaskFilter {
    fn default() -> Self {
        TaskFilter {
            todo: true,
            ongoing: true,
            done: true,
        }
    }
}

impl TaskFilter {
    pub fn shows(&self, state: TaskState) -> bool {
        match state {
            TaskState::ToDo => self.todo,
            TaskState::OnGoing => self.ongoing,
            TaskState::Done => self.done,
        }
    }

    pub fn is_all(&self) -> bool {
        *self == TaskFilter::default()
    }

    /// 這個節點是被篩掉的 TaskNode。
    pub fn filtered(&self, tree: &Tree, n: NodeId) -> bool {
        tree.task(n).is_some_and(|s| !self.shows(s))
    }

    /// 完全不畫的節點：被篩掉、而且底下沒有要顯示的節點。第一層（根節點）永遠不藏。
    pub fn hidden(&self, tree: &Tree) -> HashSet<NodeId> {
        let mut hidden = HashSet::new();
        if self.is_all() {
            return hidden;
        }
        fn walk(f: &TaskFilter, tree: &Tree, n: NodeId, hidden: &mut HashSet<NodeId>) -> bool {
            let mut any = false;
            for &c in tree.children(n) {
                any |= walk(f, tree, c, hidden);
            }
            let visible = any || !f.filtered(tree, n) || tree.parent(n) == Some(ROOT);
            if !visible {
                hidden.insert(n);
            }
            visible
        }
        for &top in tree.children(ROOT) {
            walk(self, tree, top, &mut hidden);
        }
        hidden
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inflate(&self, d: f32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn distance_to(&self, x: f32, y: f32) -> f32 {
        let dx = (self.x - x).max(0.0).max(x - self.right());
        let dy = (self.y - y).max(0.0).max(y - self.bottom());
        (dx * dx + dy * dy).sqrt()
    }
    fn scaled(&self, s: f32) -> Rect {
        Rect::new(self.x * s, self.y * s, self.w * s, self.h * s)
    }
}

/// 拖曳預覽要在目標節點旁預留的方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reserve {
    pub above: bool,
    pub below: bool,
    pub right: bool,
}

/// §7.6 的輸入。
#[derive(Clone, Debug, PartialEq)]
pub struct MovePreview {
    pub parent: NodeId,
    /// 依移動前的順序算的位置。
    pub position: usize,
    pub moving: Vec<NodeId>,
    pub copy: bool,
    pub target: NodeId,
    pub reserve: Reserve,
}

pub struct Options<'a> {
    pub selected: Option<NodeId>,
    pub is_expanded: &'a dyn Fn(NodeId) -> bool,
    pub show_index: bool,
    pub show_child_count: bool,
    pub zoom: f32,
    pub placeholder: Option<(NodeId, usize)>,
    pub preview: Option<&'a MovePreview>,
    pub is_cut: &'a dyn Fn(NodeId) -> bool,
    pub has_doc: &'a dyn Fn(NodeId) -> bool,
    /// 100% 縮放下的字寬。
    pub measure: &'a dyn Fn(&str) -> f32,
    pub line_height: f32,
    pub task_filter: TaskFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxKind {
    Normal,
    Placeholder,
    Ghost,
    Leaving,
}

#[derive(Clone, Debug)]
pub struct LBox {
    /// 佔位方塊為 None；幽靈指向原本的節點。
    pub node: Option<NodeId>,
    pub kind: BoxKind,
    pub rect: Rect,
    pub expander: Option<Rect>,
    pub doc_icon: Option<Rect>,
    /// TaskNode 的勾選框。
    pub check: Option<Rect>,
    pub task: Option<TaskState>,
    /// 狀態由 TaskNode 子節點推算（不能自己切換），勾選框畫成外框款。
    pub derived: bool,
    /// 被篩掉、但底下還有要顯示的節點，變淡畫出來當路徑。
    pub faded: bool,
    pub depth: usize,
    /// 畫出來的欄位（第一層為 0）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub column: usize,
    pub color_b: bool,
    pub rounded: bool,
    pub expanded: bool,
    pub number: Option<String>,
    pub lines: Vec<String>,
    pub number_x: f32,
    pub name_x: f32,
    /// 待剪下（或在待剪下的子樹裡）。
    pub cut: bool,
    pub selected: bool,
}

impl LBox {
    pub fn translucent(&self) -> bool {
        self.cut || self.faded || self.kind == BoxKind::Ghost
    }
    /// 文字第 i 行的頂端。
    pub fn line_top(&self, i: usize, layout: &Layout) -> f32 {
        self.rect.y + (PADDING_Y + i as f32 * layout.line_height) * layout.scale
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// 100% 的行高（整數）。
    pub line_height: f32,
    /// 100% 的單行方塊高。
    pub line_box_h: f32,
    pub boxes: Vec<LBox>,
    /// (父方塊, 子方塊)。
    pub edges: Vec<(usize, usize)>,
    /// 一般節點（含離開中）→ 方塊索引。
    pub index: HashMap<NodeId, usize>,
}

impl Layout {
    /// 一般節點（非佔位、非幽靈）的方塊。
    pub fn box_of(&self, node: NodeId) -> Option<&LBox> {
        self.index.get(&node).map(|&i| &self.boxes[i])
    }
    pub fn is_drawn(&self, node: NodeId) -> bool {
        self.box_of(node).is_some()
    }
    /// 畫在圖上的一般節點，依前序。
    pub fn drawn_nodes(&self) -> Vec<NodeId> {
        self.boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal)
            .filter_map(|b| b.node)
            .collect()
    }
    pub fn hit_box(&self, x: f32, y: f32) -> Option<&LBox> {
        self.boxes.iter().rev().find(|b| {
            b.kind != BoxKind::Placeholder && b.kind != BoxKind::Ghost && b.rect.contains(x, y)
        })
    }
    pub fn hit_expander(&self, x: f32, y: f32) -> Option<NodeId> {
        let m = EXPANDER_HIT_MARGIN * self.scale;
        self.boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal)
            .find(|b| b.expander.is_some_and(|e| e.inflate(m).contains(x, y)))
            .and_then(|b| b.node)
    }
    pub fn hit_check(&self, x: f32, y: f32) -> Option<NodeId> {
        let m = EXPANDER_HIT_MARGIN * self.scale;
        self.boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal)
            .find(|b| b.check.is_some_and(|e| e.inflate(m).contains(x, y)))
            .and_then(|b| b.node)
    }
    pub fn hit_doc_icon(&self, x: f32, y: f32) -> Option<NodeId> {
        let m = EXPANDER_HIT_MARGIN * self.scale;
        self.boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal)
            .find(|b| b.doc_icon.is_some_and(|e| e.inflate(m).contains(x, y)))
            .and_then(|b| b.node)
    }
}

// ---- 文字換行（§7.3）----

/// 依 UAX #14 換行，每行盡量放滿、不超過 `max`；過長的一段逐字形叢集斷開。
pub fn wrap(text: &str, max: f32, measure: &dyn Fn(&str) -> f32) -> Vec<String> {
    if measure(text) <= max {
        return vec![text.to_string()];
    }
    let fits = |s: &str| measure(s.trim_end()) <= max;
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut start = 0;
    for (end, _) in unicode_linebreak::linebreaks(text) {
        let seg = &text[start..end];
        start = end;
        let candidate = format!("{cur}{seg}");
        if fits(&candidate) {
            cur = candidate;
            continue;
        }
        if !cur.is_empty() {
            lines.push(cur.trim_end().to_string());
            cur.clear();
        }
        if fits(seg) {
            cur = seg.to_string();
            continue;
        }
        for g in seg.graphemes(true) {
            let candidate = format!("{cur}{g}");
            if cur.is_empty() || fits(&candidate) {
                cur = candidate;
            } else {
                lines.push(cur.trim_end().to_string());
                cur = g.to_string();
            }
        }
    }
    if !cur.trim_end().is_empty() {
        lines.push(cur.trim_end().to_string());
    }
    lines
}

// ---- 決定要畫的節點（§7.2）----

struct DNode {
    node: Option<NodeId>,
    kind: BoxKind,
    depth: usize,
    column: usize,
    number: Option<(usize, usize)>,
    child_count: usize,
    has_kids: bool,
    expanded: bool,
    cut: bool,
    children: Vec<usize>,
    parent: Option<usize>,
}

struct Builder<'a, 'b> {
    tree: &'a Tree,
    o: &'a Options<'b>,
    nodes: Vec<DNode>,
    hidden: HashSet<NodeId>,
}

impl Builder<'_, '_> {
    fn leaving(&self, n: NodeId) -> bool {
        self.o
            .preview
            .is_some_and(|p| !p.copy && p.moving.contains(&n))
    }

    /// 某父節點底下畫出來的子項目清單（含幽靈、佔位），以及編號資訊。
    fn entries(&self, parent: NodeId) -> Vec<(Option<NodeId>, BoxKind, Option<(usize, usize)>)> {
        let all_kids = self.tree.children(parent);
        // 篩掉的節點當作不存在（編號也跳過）。
        let kids: Vec<NodeId> = all_kids
            .iter()
            .copied()
            .filter(|c| !self.hidden.contains(c))
            .collect();
        let mut list: Vec<(Option<NodeId>, BoxKind)> = kids
            .iter()
            .map(|&c| {
                (
                    Some(c),
                    if self.leaving(c) {
                        BoxKind::Leaving
                    } else {
                        BoxKind::Normal
                    },
                )
            })
            .collect();
        let insert_at = |pos: usize,
                         items: Vec<(Option<NodeId>, BoxKind)>,
                         list: &mut Vec<(Option<NodeId>, BoxKind)>| {
            // 插在原樹第 pos 個子節點（略過藏起來的）之前。
            let idx = all_kids
                .get(pos..)
                .unwrap_or_default()
                .iter()
                .find_map(|k| list.iter().position(|(n, _)| *n == Some(*k)))
                .unwrap_or(list.len());
            for (i, it) in items.into_iter().enumerate() {
                list.insert(idx + i, it);
            }
        };
        if let Some(p) = self.o.preview.filter(|p| p.parent == parent) {
            insert_at(
                p.position,
                p.moving
                    .iter()
                    .map(|&m| (Some(m), BoxKind::Ghost))
                    .collect(),
                &mut list,
            );
        }
        if let Some((pp, pos)) = self.o.placeholder.filter(|(pp, _)| *pp == parent) {
            let _ = pp;
            insert_at(pos, vec![(None, BoxKind::Placeholder)], &mut list);
        }
        let orig_total = kids.len();
        let new_total = list
            .iter()
            .filter(|(_, k)| matches!(k, BoxKind::Normal | BoxKind::Ghost))
            .count();
        let mut counter = 0;
        list.into_iter()
            .map(|(n, k)| {
                let number = match k {
                    BoxKind::Placeholder => None,
                    BoxKind::Leaving => n.map(|n| {
                        let i = kids.iter().position(|&k| k == n).unwrap_or(0);
                        (i + 1, orig_total)
                    }),
                    _ => {
                        counter += 1;
                        Some((counter, new_total))
                    }
                };
                (n, k, number)
            })
            .collect()
    }

    fn child_count(&self, n: NodeId) -> usize {
        let base = self
            .tree
            .children(n)
            .iter()
            .filter(|&&c| !self.leaving(c))
            .count();
        let added = self
            .o
            .preview
            .filter(|p| p.parent == n)
            .map_or(0, |p| p.moving.len());
        base + added
    }

    fn build(
        &mut self,
        parent_node: NodeId,
        parent_idx: Option<usize>,
        depth: usize,
        column: usize,
        ghost: bool,
        cut: bool,
    ) -> Vec<usize> {
        let entries: Vec<(Option<NodeId>, BoxKind, Option<(usize, usize)>)> = if ghost {
            // 幽靈的子孫：原本的子節點，全部是幽靈。
            let kids = self.tree.children(parent_node);
            kids.iter()
                .enumerate()
                .map(|(i, &c)| (Some(c), BoxKind::Ghost, Some((i + 1, kids.len()))))
                .collect()
        } else {
            self.entries(parent_node)
        };
        let mut out = Vec::new();
        for (node, kind, number) in entries {
            let idx = self.nodes.len();
            let (has_kids, child_count, expanded) = match node {
                Some(n) => {
                    let has = if kind == BoxKind::Ghost {
                        self.tree.has_children(n)
                    } else {
                        self.tree
                            .children(n)
                            .iter()
                            .any(|c| !self.hidden.contains(c))
                    };
                    let count = if kind == BoxKind::Ghost {
                        self.tree.children(n).len()
                    } else {
                        self.child_count(n)
                    };
                    let forced = self
                        .o
                        .preview
                        .is_some_and(|p| p.parent == n && kind != BoxKind::Ghost)
                        || self.o.placeholder.is_some_and(|(pp, _)| pp == n);
                    (
                        has,
                        count,
                        has && ((self.o.is_expanded)(n) || forced) || forced,
                    )
                }
                None => (false, 0, false),
            };
            let is_cut =
                kind == BoxKind::Normal && (cut || node.is_some_and(|n| (self.o.is_cut)(n)));
            self.nodes.push(DNode {
                node,
                kind,
                depth: if kind == BoxKind::Ghost && !ghost {
                    self.tree.depth(parent_node) + 1
                } else {
                    depth
                },
                column,
                number: if self.o.show_index { number } else { None },
                child_count,
                has_kids,
                expanded,
                cut: is_cut,
                children: Vec::new(),
                parent: parent_idx,
            });
            if let (Some(n), true) = (node, expanded) {
                let child_ghost = kind == BoxKind::Ghost;
                let kids = self.build(
                    n,
                    Some(idx),
                    self.nodes[idx].depth + 1,
                    column + 1,
                    child_ghost,
                    is_cut,
                );
                self.nodes[idx].children = kids;
            }
            out.push(idx);
        }
        out
    }
}

// ---- 版面計算（§7.4）----

pub fn layout(tree: &Tree, o: &Options) -> Layout {
    let line_height = o.line_height.ceil();
    let line_box_h = line_height + 2.0 * PADDING_Y;
    let drop_gap = (line_box_h * 0.1).min(2.0);
    let mut level_gap = MIN_LEVEL_GAP.max(line_box_h);
    if o.preview.is_some_and(|p| p.reserve.right) {
        level_gap = level_gap.max(drop_gap + line_box_h + DROP_ZONE_CLEARANCE);
    }

    let mut b = Builder {
        tree,
        o,
        nodes: Vec::new(),
        hidden: o.task_filter.hidden(tree),
    };
    let tops = b.build(ROOT, None, 1, 0, false, false);
    let nodes = b.nodes;
    if nodes.is_empty() {
        return Layout {
            width: 1.0,
            height: 1.0,
            scale: 1.0,
            line_height,
            line_box_h,
            ..Default::default()
        };
    }

    // 文字與每欄的寬度。
    let measure = |s: &str| (o.measure)(s).ceil();
    let columns = nodes.iter().map(|n| n.column).max().unwrap_or(0) + 1;
    let mut col_number = vec![0f32; columns];
    let mut col_name = vec![0f32; columns];
    let mut col_expander = vec![false; columns];
    let mut col_doc = vec![false; columns];
    let mut col_check = vec![false; columns];
    let mut texts: Vec<(Option<String>, Vec<String>)> = Vec::with_capacity(nodes.len());
    for n in &nodes {
        let number = n.number.map(|(i, total)| {
            let digits = total.to_string().len();
            format!("<{i:0digits$}>")
        });
        let lines = match n.node {
            None => Vec::new(),
            Some(id) => {
                let mut name = tree.name(id).to_string();
                // 有直屬 TaskNode 子節點的 TaskNode：(完成數/TaskNode 子節點數)，含被篩掉的、不含一般子節點。
                let tasks: Vec<TaskState> = if tree.task(id).is_some() {
                    tree.task_children(id).collect()
                } else {
                    Vec::new()
                };
                if o.show_child_count && !tasks.is_empty() {
                    let done = tasks.iter().filter(|&&s| s == TaskState::Done).count();
                    name = format!("{name} ({done}/{})", tasks.len());
                } else if o.show_child_count && n.child_count > 0 {
                    name = format!("{name} ({})", n.child_count);
                }
                wrap(&name, MAX_NAME_WIDTH, &|s| (o.measure)(s))
            }
        };
        let c = n.column;
        if let Some(num) = &number {
            col_number[c] = col_number[c].max(measure(num));
        }
        let name_w = if n.kind == BoxKind::Placeholder {
            line_height * PLACEHOLDER_NAME_LINES
        } else {
            lines.iter().map(|l| measure(l)).fold(0.0, f32::max)
        };
        col_name[c] = col_name[c].max(name_w);
        col_expander[c] |= n.has_kids;
        col_doc[c] |= n.kind != BoxKind::Placeholder && n.node.is_some_and(|id| (o.has_doc)(id));
        col_check[c] |= n.node.is_some_and(|id| tree.task(id).is_some());
        texts.push((number, lines));
    }

    struct Col {
        x: f32,
        w: f32,
        name_offset: f32,
        check_offset: f32,
    }
    let mut cols = Vec::with_capacity(columns);
    let mut x = MARGIN;
    for c in 0..columns {
        let check_offset = PADDING_X
            + if col_number[c] > 0.0 {
                col_number[c] + NUMBER_GAP
            } else {
                0.0
            };
        let name_offset = check_offset
            + if col_check[c] {
                CHECK_SIZE + CHECK_GAP
            } else {
                0.0
            };
        let mut icon_area = 0.0;
        if col_doc[c] {
            icon_area += DOC_ICON_WIDTH;
        }
        if col_expander[c] {
            icon_area += EXPANDER_SIZE;
        }
        if col_doc[c] && col_expander[c] {
            icon_area += DOC_ICON_GAP;
        }
        let right = if icon_area > 0.0 {
            EXPANDER_GAP + icon_area + EXPANDER_RIGHT
        } else {
            PADDING_X
        };
        let w = line_box_h.max(name_offset + col_name[c] + right);
        cols.push(Col {
            x,
            w,
            name_offset,
            check_offset,
        });
        x += w + level_gap;
    }
    let width = x - level_gap + MARGIN;

    // 垂直位置。
    let clearance = (drop_gap + line_box_h * 0.75 + 8.0 - ROW_GAP).max(0.0);
    let target = o.preview.map(|p| (p.target, p.reserve));
    let mut tops_y = vec![0f32; nodes.len()];
    let box_h = |i: usize| texts[i].1.len().max(1) as f32 * line_height + 2.0 * PADDING_Y;

    fn shift(nodes: &[DNode], tops_y: &mut [f32], i: usize, dy: f32) {
        tops_y[i] += dy;
        for &c in &nodes[i].children {
            shift(nodes, tops_y, c, dy);
        }
    }

    fn place(
        i: usize,
        top: f32,
        nodes: &[DNode],
        tops_y: &mut [f32],
        box_h: &dyn Fn(usize) -> f32,
        target: Option<(NodeId, Reserve)>,
        clearance: f32,
    ) -> f32 {
        let h = box_h(i);
        let reserve = target
            .filter(|(t, _)| nodes[i].node == Some(*t) && nodes[i].kind != BoxKind::Ghost)
            .map(|(_, r)| r);
        let (above, below) = reserve.map_or((0.0, 0.0), |r| {
            (
                if r.above { clearance } else { 0.0 },
                if r.below { clearance } else { 0.0 },
            )
        });
        if nodes[i].children.is_empty() {
            tops_y[i] = top + above;
            return top + above + h + below;
        }
        let mut cursor = top;
        let mut bottom = top;
        for (k, &c) in nodes[i].children.iter().enumerate() {
            if k > 0 {
                cursor = bottom + ROW_GAP;
            }
            bottom = place(c, cursor, nodes, tops_y, box_h, target, clearance);
        }
        let first = nodes[i].children[0];
        let last = *nodes[i].children.last().unwrap_or(&first);
        let center = (tops_y[first] + box_h(first) / 2.0 + tops_y[last] + box_h(last) / 2.0) / 2.0;
        tops_y[i] = center - h / 2.0;
        let need_top = top + above;
        if tops_y[i] < need_top {
            let dy = need_top - tops_y[i];
            shift(nodes, tops_y, i, dy);
            bottom += dy;
        }
        let box_bottom = tops_y[i] + h;
        bottom.max(box_bottom + below)
    }

    let mut cursor = MARGIN;
    let mut bottom = MARGIN;
    for (k, &t) in tops.iter().enumerate() {
        if k > 0 {
            cursor = bottom + ROW_GAP;
        }
        bottom = place(t, cursor, &nodes, &mut tops_y, &box_h, target, clearance);
    }
    let height = bottom + MARGIN;

    let scale = o
        .zoom
        .min(MAX_BITMAP_SIDE / width)
        .min(MAX_BITMAP_SIDE / height);

    // 底色分組：每欄由上往下，同一父節點的子節點算一組。
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by(|&a, &b| tops_y[a].total_cmp(&tops_y[b]));
    let mut color_b = vec![false; nodes.len()];
    let mut last_group: Vec<Option<(Option<usize>, bool)>> = vec![None; columns];
    for &i in &order {
        let c = nodes[i].column;
        if c == 0 {
            continue;
        }
        let flag = match last_group[c] {
            Some((p, f)) if p == nodes[i].parent => f,
            Some((_, f)) => !f,
            None => false,
        };
        last_group[c] = Some((nodes[i].parent, flag));
        color_b[i] = flag;
    }

    let selected = o.selected;
    let sel_in_moving = o.preview.is_some_and(|p| {
        selected.is_some_and(|s| {
            p.moving
                .iter()
                .any(|&m| m == s || tree.is_descendant_of(s, m))
        })
    });
    let mut boxes = Vec::with_capacity(nodes.len());
    let mut edges = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let col = &cols[n.column];
        let h = box_h(i);
        let rect = Rect::new(col.x, tops_y[i], col.w, h);
        let expander = n.has_kids.then(|| {
            Rect::new(
                rect.right() - EXPANDER_RIGHT - EXPANDER_SIZE,
                rect.center_y() - EXPANDER_SIZE / 2.0,
                EXPANDER_SIZE,
                EXPANDER_SIZE,
            )
        });
        let has_doc = n.kind != BoxKind::Placeholder && n.node.is_some_and(|id| (o.has_doc)(id));
        let doc_icon = has_doc.then(|| {
            let right = if col_expander[n.column] {
                rect.right() - EXPANDER_RIGHT - EXPANDER_SIZE - DOC_ICON_GAP
            } else {
                rect.right() - EXPANDER_RIGHT
            };
            Rect::new(
                right - DOC_ICON_WIDTH,
                rect.center_y() - DOC_ICON_HEIGHT / 2.0,
                DOC_ICON_WIDTH,
                DOC_ICON_HEIGHT,
            )
        });
        let is_sel = n.node.is_some()
            && n.node == selected
            && match n.kind {
                BoxKind::Ghost => sel_in_moving,
                BoxKind::Normal | BoxKind::Leaving => !sel_in_moving,
                BoxKind::Placeholder => false,
            };
        let task = n.node.and_then(|id| tree.task(id));
        let check = task.filter(|_| n.kind != BoxKind::Placeholder).map(|_| {
            let top = rect.y + PADDING_Y + (line_height - CHECK_SIZE) / 2.0;
            Rect::new(col.x + col.check_offset, top, CHECK_SIZE, CHECK_SIZE)
        });
        let faded = n.kind != BoxKind::Placeholder
            && n.node.is_some_and(|id| o.task_filter.filtered(tree, id));
        let (number, lines) = texts[i].clone();
        boxes.push(LBox {
            node: n.node,
            kind: n.kind,
            rect: rect.scaled(scale),
            expander: expander.map(|r| r.scaled(scale)),
            doc_icon: doc_icon.map(|r| r.scaled(scale)),
            check: check.map(|r| r.scaled(scale)),
            task,
            derived: task.is_some() && n.node.is_some_and(|id| tree.has_task_children(id)),
            faded,
            depth: n.depth,
            column: n.column,
            color_b: color_b[i],
            rounded: n.has_kids,
            expanded: n.expanded,
            number,
            lines,
            number_x: (col.x + PADDING_X) * scale,
            name_x: (col.x + col.name_offset) * scale,
            cut: n.cut,
            selected: is_sel,
        });
        if let Some(p) = n.parent {
            edges.push((p, i));
        }
    }
    let index = boxes
        .iter()
        .enumerate()
        .filter(|(_, b)| matches!(b.kind, BoxKind::Normal | BoxKind::Leaving))
        .filter_map(|(i, b)| b.node.map(|n| (n, i)))
        .collect();
    Layout {
        width: width * scale,
        height: height * scale,
        scale,
        line_height,
        line_box_h,
        boxes,
        edges,
        index,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(s: &str) -> f32 {
        s.chars()
            .map(|c| if c.is_ascii() { 8.0 } else { 15.0 })
            .sum()
    }

    fn opts<'a>(
        expanded: &'a dyn Fn(NodeId) -> bool,
        no: &'a dyn Fn(NodeId) -> bool,
        m: &'a dyn Fn(&str) -> f32,
    ) -> Options<'a> {
        Options {
            selected: None,
            is_expanded: expanded,
            show_index: false,
            show_child_count: false,
            zoom: 1.0,
            placeholder: None,
            preview: None,
            is_cut: no,
            has_doc: no,
            measure: m,
            line_height: 14.67,
            task_filter: TaskFilter::default(),
        }
    }

    fn sample() -> Tree {
        let mut t = Tree::new();
        t.add_path(&["Root", "Item 01"]);
        t.add_path(&["Root", "Item 02"]);
        t.add_path(&["Root", "Item 03", "Item 04"]);
        t.add_path(&["Root", "Item 03", "Item 05"]);
        t
    }

    #[test]
    fn single_line_rows_match_leaf_per_row() {
        let t = sample();
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let l = layout(&t, &opts(&all, &no, &measure));
        let pitch = l.line_box_h + ROW_GAP;
        let leaves: Vec<f32> = l
            .boxes
            .iter()
            .filter(|b| b.expander.is_none())
            .map(|b| b.rect.y)
            .collect();
        for (i, y) in leaves.iter().enumerate() {
            assert!((y - (MARGIN + i as f32 * pitch)).abs() < 0.01, "{leaves:?}");
        }
        // 第一層 A 色；第二層第一組 A、第三層 Item 04/05 是第一組。
        assert!(!l.boxes[0].color_b);
        assert!(l.boxes[0].rounded);
    }

    #[test]
    fn collapsed_node_hides_children_and_keeps_rounded() {
        let t = sample();
        let no = |_: NodeId| false;
        let l = layout(&t, &opts(&no, &no, &measure));
        assert_eq!(l.boxes.len(), 1);
        assert!(l.boxes[0].rounded && !l.boxes[0].expanded && l.boxes[0].expander.is_some());
    }

    #[test]
    fn numbering_is_zero_padded() {
        let mut t = Tree::new();
        for i in 1..=12 {
            t.add_path(&[format!("n{i}")]);
        }
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let mut o = opts(&all, &no, &measure);
        o.show_index = true;
        let l = layout(&t, &o);
        assert_eq!(l.boxes[2].number.as_deref(), Some("<03>"));
    }

    #[test]
    fn zoom_scales_rects() {
        let t = sample();
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let a = layout(&t, &opts(&all, &no, &measure));
        let mut o = opts(&all, &no, &measure);
        o.zoom = 2.0;
        let b = layout(&t, &o);
        for (x, y) in a.boxes.iter().zip(&b.boxes) {
            assert!((x.rect.w * 2.0 - y.rect.w).abs() < 0.01);
            assert!((x.rect.y * 2.0 - y.rect.y).abs() < 0.01);
            assert_eq!(x.lines, y.lines);
        }
    }

    #[test]
    fn long_names_wrap() {
        let cjk: String = std::iter::repeat_n('中', 30).collect();
        let lines = wrap(&cjk, MAX_NAME_WIDTH, &measure);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| measure(l) <= MAX_NAME_WIDTH));
        let word: String = std::iter::repeat_n('a', 80).collect();
        let lines = wrap(&word, MAX_NAME_WIDTH, &measure);
        assert!(lines.len() >= 3 && lines.iter().all(|l| measure(l) <= MAX_NAME_WIDTH));
        let words = wrap(&"hello world ".repeat(10), MAX_NAME_WIDTH, &measure);
        assert!(words.iter().all(|l| !l.ends_with(' ')));

        let mut t = Tree::new();
        t.add_path(&[cjk.as_str()]);
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let l = layout(&t, &opts(&all, &no, &measure));
        assert!((l.boxes[0].rect.h - (2.0 * 15.0 + 2.0 * PADDING_Y)).abs() < 0.01);
    }

    #[test]
    fn tall_parent_with_one_child_is_centered() {
        let cjk: String = std::iter::repeat_n('中', 30).collect();
        let mut t = Tree::new();
        t.add_path(&[cjk.as_str(), "c"]);
        t.add_path(&["next", "d"]);
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let l = layout(&t, &opts(&all, &no, &measure));
        let (p, c, n) = (&l.boxes[0], &l.boxes[1], &l.boxes[2]);
        assert!((p.rect.center_y() - c.rect.center_y()).abs() < 0.01);
        assert!(p.rect.y >= MARGIN - 0.01);
        assert!(n.rect.y >= p.rect.bottom());
    }

    #[test]
    fn doc_icon_column_alignment() {
        let mut t = Tree::new();
        let x = t.add_path(&["a", "x"]).unwrap();
        let a = t.parent(x).unwrap();
        let b = t.add_path(&["b"]).unwrap();
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let base = layout(&t, &opts(&all, &no, &measure));
        let has = move |n: NodeId| n == b || n == a;
        let mut o = opts(&all, &no, &measure);
        o.has_doc = &has;
        let l = layout(&t, &o);
        let icons: Vec<f32> = l
            .boxes
            .iter()
            .filter(|x| x.column == 0)
            .filter_map(|x| x.doc_icon.map(|r| r.x))
            .collect();
        assert_eq!(icons.len(), 2);
        assert_eq!(icons[0], icons[1]);
        assert_eq!(base.boxes[1].rect.w, l.boxes[1].rect.w);
    }

    #[test]
    fn move_preview_marks_leaving_and_ghost() {
        let t = sample();
        let root = t.children(ROOT)[0];
        let i1 = t.children(root)[0];
        let i3 = t.children(root)[2];
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let p = MovePreview {
            parent: i3,
            position: 2,
            moving: vec![i1],
            copy: false,
            target: i3,
            reserve: Reserve {
                right: true,
                ..Default::default()
            },
        };
        let mut o = opts(&all, &no, &measure);
        o.preview = Some(&p);
        o.show_index = true;
        let l = layout(&t, &o);
        let leaving = l.boxes.iter().find(|b| b.kind == BoxKind::Leaving).unwrap();
        assert_eq!(leaving.number.as_deref(), Some("<1>"));
        let ghost = l.boxes.iter().find(|b| b.kind == BoxKind::Ghost).unwrap();
        assert_eq!(ghost.number.as_deref(), Some("<3>"));
        assert_eq!(ghost.depth, 3);
        let i2box = l.box_of(t.children(root)[1]).unwrap();
        assert_eq!(i2box.number.as_deref(), Some("<1>"));
    }

    fn task_sample() -> (Tree, [NodeId; 5]) {
        let mut t = Tree::new();
        let a = t.add_path(&["Root", "P", "A"]).unwrap();
        let b = t.add_path(&["Root", "P", "B"]).unwrap();
        let n = t.add_path(&["Root", "P", "N"]).unwrap();
        let p = t.parent(a).unwrap();
        let root = t.parent(p).unwrap();
        t.set_task(p, Some(TaskState::OnGoing));
        t.set_task(a, Some(TaskState::Done));
        t.set_task(b, Some(TaskState::ToDo));
        (t, [root, p, a, b, n])
    }

    #[test]
    fn task_count_and_checkbox() {
        let (mut t, [root, p, a, b, n]) = task_sample();
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let mut o = opts(&all, &no, &measure);
        o.show_child_count = true;
        let l = layout(&t, &o);
        // 只算直屬 TaskNode 子節點；一般子節點 N 不算。
        assert_eq!(l.box_of(p).unwrap().lines, ["P (1/2)"]);
        assert_eq!(l.box_of(root).unwrap().lines, ["Root (1)"]);
        // 勾選框在名稱左邊，同一欄的名稱對齊。
        let (ba, bn) = (l.box_of(a).unwrap(), l.box_of(n).unwrap());
        let c = ba.check.unwrap();
        assert!(bn.check.is_none());
        assert!(c.right() <= ba.name_x && ba.name_x == bn.name_x);
        assert_eq!(l.hit_check(c.x + 1.0, c.y + 1.0), Some(a));
        assert_eq!(l.box_of(b).unwrap().task, Some(TaskState::ToDo));
        assert!(l.box_of(p).unwrap().derived && !ba.derived);
        // 底下只有一般子節點的 TaskNode 不顯示 (0/0)。
        t.set_task(a, None);
        t.set_task(b, None);
        let l = layout(&t, &o);
        assert_eq!(l.box_of(p).unwrap().lines, ["P (3)"]);
    }

    #[test]
    fn task_filter_hides_and_fades() {
        let (t, [root, p, a, b, n]) = task_sample();
        let all = |_: NodeId| true;
        let no = |_: NodeId| false;
        let mut o = opts(&all, &no, &measure);
        o.show_index = true;
        o.task_filter.done = false;
        let l = layout(&t, &o);
        assert!(!l.is_drawn(a));
        // 編號跳過藏起來的節點。
        assert_eq!(l.box_of(b).unwrap().number.as_deref(), Some("<1>"));
        assert_eq!(l.box_of(n).unwrap().number.as_deref(), Some("<2>"));
        // 被篩掉但底下有要顯示的節點：變淡當路徑。
        o.task_filter.ongoing = false;
        let l = layout(&t, &o);
        assert!(l.box_of(p).unwrap().faded && l.is_drawn(b));
        // 三個都取消：只剩一般節點與通往它們的變淡路徑。
        o.task_filter.todo = false;
        let l = layout(&t, &o);
        assert_eq!(l.drawn_nodes(), [root, p, n]);
        assert!(l.box_of(p).unwrap().faded && !l.box_of(root).unwrap().faded);
        // 根節點永遠不被完全藏起來。
        let mut t2 = Tree::new();
        let r = t2.add_path(&["R"]).unwrap();
        t2.set_task(r, Some(TaskState::ToDo));
        let l = layout(&t2, &o);
        assert!(l.box_of(r).unwrap().faded);
    }
}
