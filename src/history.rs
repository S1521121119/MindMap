//! 復原／重做（規格 §4）：每一步只記差異，由 `Document` 套用在樹上。

use std::collections::VecDeque;

use crate::tree::{NodeId, ROOT, TaskState, Tree};

pub const CAPACITY: usize = 50;

/// 一個節點的搬移記錄。
#[derive(Clone, Debug)]
pub struct MoveRec {
    pub node: NodeId,
    pub from_parent: NodeId,
    pub from_index: usize,
    pub from_name: String,
    pub to_parent: NodeId,
    pub to_index: usize,
    pub to_name: String,
}

/// 一個節點 TaskNode 狀態的變化（`None` 是一般節點）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskChange {
    pub node: NodeId,
    pub before: Option<TaskState>,
    pub after: Option<TaskState>,
}

#[derive(Clone, Debug)]
pub enum Step {
    Deselect(NodeId),
    /// 插入或移除：`items` 依位置排序。
    Structure {
        parent: NodeId,
        items: Vec<(usize, NodeId)>,
        inserted: bool,
    },
    Rename {
        node: NodeId,
        old: String,
        new: String,
    },
    /// 一次改好幾個名稱：節點、舊名稱、新名稱。
    RenameAll(Vec<(NodeId, String, String)>),
    Move(Vec<MoveRec>),
    Wrap {
        group: NodeId,
        parent: NodeId,
        index: usize,
        name: String,
        recs: Vec<MoveRec>,
    },
    Group(Vec<Step>),
    /// TaskNode 狀態的快照：`targets` 是使用者切換的節點；空的表示只是結構異動附帶的連動。
    SetTask {
        targets: Vec<NodeId>,
        changes: Vec<TaskChange>,
    },
}

/// 套用一步的結果。
#[derive(Clone, Debug, Default)]
pub struct Applied {
    pub focus: Option<NodeId>,
    pub nodes: Vec<NodeId>,
    pub tree_changed: bool,
    pub clears_selection: bool,
    /// 只是附帶的連動：和其他步驟合併時不決定焦點與節點。
    pub secondary: bool,
}

impl Step {
    pub fn apply(&self, tree: &mut Tree, undo: bool) -> Applied {
        match self {
            Step::Deselect(node) => Applied {
                focus: undo.then_some(*node),
                nodes: Vec::new(),
                tree_changed: false,
                clears_selection: !undo,
                secondary: false,
            },
            Step::Structure {
                parent,
                items,
                inserted,
            } => {
                let attach = *inserted != undo;
                let nodes: Vec<NodeId> = items.iter().map(|&(_, n)| n).collect();
                if attach {
                    for &(pos, n) in items {
                        tree.attach_at(*parent, pos, n);
                    }
                    Applied {
                        focus: nodes.first().copied(),
                        nodes,
                        tree_changed: true,
                        clears_selection: false,
                        secondary: false,
                    }
                } else {
                    for &n in &nodes {
                        tree.detach(n);
                    }
                    let first = items.first().map_or(0, |&(p, _)| p);
                    let siblings = tree.children(*parent);
                    let focus = if let Some(&s) = siblings.get(first).or(siblings.last()) {
                        Some(s)
                    } else if *parent == ROOT {
                        None
                    } else {
                        Some(*parent)
                    };
                    Applied {
                        focus,
                        nodes,
                        tree_changed: true,
                        clears_selection: false,
                        secondary: false,
                    }
                }
            }
            Step::Rename { node, old, new } => {
                tree.rename(*node, if undo { old.clone() } else { new.clone() });
                Applied {
                    focus: Some(*node),
                    nodes: vec![*node],
                    tree_changed: true,
                    clears_selection: false,
                    secondary: false,
                }
            }
            Step::RenameAll(recs) => {
                tree.rename_all(
                    recs.iter()
                        .map(|(n, old, new)| (*n, if undo { old } else { new }.as_str())),
                );
                let nodes: Vec<NodeId> = recs.iter().map(|r| r.0).collect();
                Applied {
                    focus: nodes.first().copied(),
                    nodes,
                    tree_changed: true,
                    clears_selection: false,
                    secondary: false,
                }
            }
            Step::Move(recs) => {
                apply_moves(tree, recs, undo);
                let nodes: Vec<NodeId> = recs.iter().map(|r| r.node).collect();
                Applied {
                    focus: nodes.first().copied(),
                    nodes,
                    tree_changed: true,
                    clears_selection: false,
                    secondary: false,
                }
            }
            Step::Wrap {
                group,
                parent,
                index,
                recs,
                ..
            } => {
                for r in recs {
                    tree.detach(r.node);
                }
                let nodes: Vec<NodeId> = recs.iter().map(|r| r.node).collect();
                if undo {
                    tree.detach(*group);
                    apply_attach(tree, recs, true);
                    Applied {
                        focus: nodes.first().copied(),
                        nodes,
                        tree_changed: true,
                        clears_selection: false,
                        secondary: false,
                    }
                } else {
                    tree.attach_at(*parent, *index, *group);
                    apply_attach(tree, recs, false);
                    Applied {
                        focus: Some(*group),
                        nodes: vec![*group],
                        tree_changed: true,
                        clears_selection: false,
                        secondary: false,
                    }
                }
            }
            Step::SetTask { targets, changes } => {
                for c in changes {
                    tree.set_task(c.node, if undo { c.before } else { c.after });
                }
                Applied {
                    focus: targets.first().copied(),
                    nodes: targets.clone(),
                    tree_changed: true,
                    clears_selection: false,
                    secondary: targets.is_empty(),
                }
            }
            Step::Group(steps) => {
                let results: Vec<Applied> = if undo {
                    steps.iter().rev().map(|s| s.apply(tree, true)).collect()
                } else {
                    steps.iter().map(|s| s.apply(tree, false)).collect()
                };
                merge(results)
            }
        }
    }
}

fn apply_moves(tree: &mut Tree, recs: &[MoveRec], undo: bool) {
    for r in recs {
        tree.detach(r.node);
    }
    apply_attach(tree, recs, undo);
}

/// 依目標位置由小到大改名並接回（節點都已脫離）。
fn apply_attach(tree: &mut Tree, recs: &[MoveRec], undo: bool) {
    let mut order: Vec<&MoveRec> = recs.iter().collect();
    if undo {
        order.sort_by_key(|r| r.from_index);
    } else {
        order.sort_by_key(|r| r.to_index);
    }
    for r in order {
        let (parent, index, name) = if undo {
            (r.from_parent, r.from_index, &r.from_name)
        } else {
            (r.to_parent, r.to_index, &r.to_name)
        };
        tree.rename_detached(r.node, name.clone());
        tree.attach_at(parent, index, r.node);
    }
}

fn merge(results: Vec<Applied>) -> Applied {
    let clears = results.iter().any(|r| r.clears_selection);
    let mut changed: Vec<&Applied> = results
        .iter()
        .filter(|r| r.tree_changed && !r.secondary)
        .collect();
    if changed.is_empty() {
        changed = results.iter().filter(|r| r.tree_changed).collect();
    }
    let mut out = match changed.len() {
        0 => results.first().cloned().unwrap_or_default(),
        1 => changed[0].clone(),
        _ => Applied {
            focus: changed[0].focus,
            nodes: changed
                .iter()
                .flat_map(|r| r.nodes.iter().copied())
                .collect(),
            tree_changed: true,
            clears_selection: false,
            secondary: false,
        },
    };
    out.clears_selection = clears;
    out
}

/// undo／redo 兩個堆疊，加上可巢狀的群組。
#[derive(Default)]
pub struct History {
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    depth: usize,
    pending: Vec<Step>,
}

impl History {
    pub fn begin(&mut self) {
        self.depth += 1;
    }

    pub fn end(&mut self) {
        self.depth -= 1;
        if self.depth == 0 {
            let mut steps = std::mem::take(&mut self.pending);
            match steps.len() {
                0 => {}
                1 => self.push(steps.remove(0)),
                _ => self.push(Step::Group(steps)),
            }
        }
    }

    pub fn record(&mut self, step: Step) {
        if self.depth > 0 {
            self.pending.push(step);
        } else {
            self.push(step);
        }
    }

    fn push(&mut self, step: Step) {
        self.redo.clear();
        self.undo.push_back(step);
        while self.undo.len() > CAPACITY {
            self.undo.pop_front();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, tree: &mut Tree) -> Option<Applied> {
        let step = self.undo.pop_back()?;
        let result = step.apply(tree, true);
        self.redo.push(step);
        Some(result)
    }

    pub fn redo(&mut self, tree: &mut Tree) -> Option<Applied> {
        let step = self.redo.pop()?;
        let result = step.apply(tree, false);
        self.undo.push_back(step);
        Some(result)
    }

    /// 復原最新一步，而且不放進重做清單（CancelGroup）。
    pub fn discard_last(&mut self, tree: &mut Tree) -> Option<Applied> {
        let step = self.undo.pop_back()?;
        Some(step.apply(tree, true))
    }

    /// 最新一步的 Wrap：可能單獨一步，或是後面跟著連動的 SetTask。
    pub fn last_wrap_mut(&mut self) -> Option<&mut Step> {
        match self.undo.back_mut()? {
            s @ Step::Wrap { .. } => Some(s),
            Step::Group(steps)
                if matches!(steps.first(), Some(Step::Wrap { .. }))
                    && steps[1..].iter().all(|s| matches!(s, Step::SetTask { .. })) =>
            {
                steps.first_mut()
            }
            _ => None,
        }
    }
}
