//! 應用程式外殼與畫布（§8～§10）：把 GPUI 的輸入翻成 `MindMap` 的呼叫，執行檔案與剪貼簿動作。

mod doc_window;
mod files;
mod find_history;
mod find_window;
mod finder;
mod html_export;
mod image;
mod ime;
mod markdown_export;
mod menu;
mod minimap;
mod owned_window;
mod paint;
mod recent;
mod search_list;

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::base::input::{
    EditorScrollbarContext, InputEditorStyle, InputEvent, Textarea, TextareaState,
};
use gpui_kit::*;

use crate::document::{Document, TreeEdited};
use crate::formats::{csv, native, paste_text, tree_text};
use crate::interaction::{AddHint, AddMark, AddSide, DropPoint, MindMap, Nav, PasteMode, PendingCut, Reorder};
use crate::layout::{self, BoxKind, Rect};
use crate::tree::{NodeId, ROOT, Subtree, TaskState, normalize_name};
use crate::{docs, layout::wrap};

pub use menu::Cmd;
use paint::{FONT_FAMILY, FONT_PX};

actions!(mind_map, [TabKey, ShiftTabKey, CommitEdit, CancelEdit]);

const CONTEXT: &str = "MindMap";
const EDIT_CONTEXT: &str = "NodeEdit";
const EDIT_INPUT: &str = "NodeEdit > Input";
const DRAG_THRESHOLD: f32 = 2.0;
/// 圖比視窗大時，可以捲過圖邊緣的距離。
const PAN_OVERSCROLL: f32 = 48.0;
const ENSURE_VISIBLE_MARGIN: f32 = 12.0;
const WHEEL_NOTCH: f32 = 120.0;
const MENU_BAR_H: f32 = 26.0;
/// gpui-base 的多行文字框在換行寬度右側保留的空間（input/base/element.rs 的 RIGHT_MARGIN）。
const TEXTAREA_RIGHT_MARGIN: f32 = 10.0;
/// 編輯框寬度多留的空間：文字框實際排版的字寬和量測值可能差一點點，沒有餘裕時最後一個字會被折到下一行。
const EDIT_WIDTH_SLACK: f32 = 4.0;
const STATUS_BAR_H: f32 = 24.0;

pub fn run() {
    let start = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        // 捲軸一律顯示：預設要移上去或捲動才出現，看不出文件還有下文。
        let bars = &mut gpui_kit::base::Theme::global_mut(cx).scrollbar;
        *bars = bars
            .clone()
            .with_mode(gpui_kit::base::ScrollbarMode::Always);
        cx.bind_keys([
            KeyBinding::new("tab", TabKey, Some(CONTEXT)),
            KeyBinding::new("shift-tab", ShiftTabKey, Some(CONTEXT)),
            // 就地編輯框：Enter（不論修飾鍵）一律套用，不插入換行；Tab 視為失去焦點。
            KeyBinding::new("enter", CommitEdit, Some(EDIT_INPUT)),
            KeyBinding::new("shift-enter", CommitEdit, Some(EDIT_INPUT)),
            KeyBinding::new("ctrl-enter", CommitEdit, Some(EDIT_INPUT)),
            KeyBinding::new("alt-enter", CommitEdit, Some(EDIT_INPUT)),
            KeyBinding::new("escape", CancelEdit, Some(EDIT_INPUT)),
            KeyBinding::new("tab", TabKey, Some(EDIT_INPUT)),
            KeyBinding::new("shift-tab", ShiftTabKey, Some(EDIT_INPUT)),
            KeyBinding::new("tab", TabKey, Some(find_window::CONTEXT)),
            KeyBinding::new("shift-tab", ShiftTabKey, Some(find_window::CONTEXT)),
            KeyBinding::new("up", find_window::FindUp, Some(find_window::CONTEXT)),
            KeyBinding::new("down", find_window::FindDown, Some(find_window::CONTEXT)),
            KeyBinding::new("tab", TabKey, Some(find_window::INPUT)),
            KeyBinding::new("shift-tab", ShiftTabKey, Some(find_window::INPUT)),
            KeyBinding::new("up", find_window::FindUp, Some(find_window::INPUT)),
            KeyBinding::new("down", find_window::FindDown, Some(find_window::INPUT)),
        ]);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(800.), px(600.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("未命名 - MindMap".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let start = start.clone();
        let opened = gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| MapView::new(start, window, cx))
        });
        if opened.is_err() {
            cx.quit();
        }
    });
}

/// 就地編輯的對象。
#[derive(Clone, Debug)]
enum EditKind {
    Rename(NodeId),
    Insert {
        parent: NodeId,
        position: usize,
        /// 新節點的 TaskNode 狀態（新增兄弟時繼承參考節點）。
        task: Option<TaskState>,
    },
    CreateChild {
        parent: NodeId,
    },
    Group {
        group: NodeId,
        prev_marks: Vec<NodeId>,
    },
}

struct EditSession {
    kind: EditKind,
    input: Entity<TextareaState>,
    /// 互動模式的警告開著時，失去焦點不算結束。
    warning_open: bool,
    _subs: Vec<Subscription>,
}

/// 拖曳搬移的狀態。選取與多選在放下之前都不動，所以取消時不必還原。
struct DragState {
    moving: Vec<NodeId>,
    /// `moving` 與它們的所有子孫。
    subtree: Rc<HashSet<NodeId>>,
    held: NodeId,
    /// 按下的位置（100% 縮放的圖座標）。
    grab: (f32, f32),
    pos: Point<Pixels>,
    /// 離游標最近的落點。
    drop: Option<DropPoint>,
    /// 游標進入落點的感應範圍，放開就會接上。
    active: bool,
    copy: bool,
}

enum Gesture {
    None,
    /// 左鍵按下，還沒超過拖曳門檻。
    Press {
        pos: Point<Pixels>,
        node: Option<NodeId>,
        ctrl: bool,
        icon: Option<Icon>,
    },
    Drag(DragState),
    Marquee {
        start: (f32, f32),
        current: (f32, f32),
        base: Vec<NodeId>,
    },
    Pan {
        start_mouse: Point<Pixels>,
        start_origin: (f32, f32),
        right: bool,
    },
    RightPress {
        pos: Point<Pixels>,
        zoomed: bool,
    },
    /// 左鍵按在新增圓標上。
    Add(AddHint),
    /// 拖曳搜尋結果清單的上緣；`start` 是按下時的游標高度與清單高度。
    ResizeList {
        start: (f32, f32),
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Icon {
    Expander(NodeId),
    Doc(NodeId),
    /// TaskNode 的勾選框。
    Check(NodeId),
}

/// 剪貼簿上一次寫入的內容（§12 D7 的替代做法：metadata 沒有時以文字比對）。
struct LastClip {
    text: String,
    native: String,
}

pub struct MapView {
    map: MindMap,
    focus: FocusHandle,
    /// 圖面原點相對於畫布左上角（不含垂直置中）。
    origin: (f32, f32),
    viewport: Bounds<Pixels>,
    edit: Option<EditSession>,
    gesture: Gesture,
    wheel_accum: f32,
    menu: Option<menu::OpenMenu>,
    last_clip: Option<LastClip>,
    needs_layout: bool,
    line_height: f32,
    hover_node: bool,
    /// 滑鼠附近的節點浮現的新增圓標（§8.9）。
    add_hint: Option<AddHint>,
    /// 用 Esc 收起圓標的節點：游標換到別的節點或離開之前不再浮現。
    add_dismissed: Option<NodeId>,
    /// 上次更新圓標時的游標位置：系統會在滑鼠沒動時也送移動事件，那種不算。
    add_mouse: Point<Pixels>,
    overlay: Option<files::Overlay>,
    search: Option<finder::Finder>,
    /// 正在顯示的成功提示（「複製成功」「存檔成功」）；數字是第幾次提示，讓舊的計時器不會提早關掉新的。
    notice: Option<(u64, &'static str)>,
    notice_count: u64,
    /// 正在小地圖上按住拖曳。
    minimap_drag: bool,
    /// `Alt` 鍵的狀態（功能表便捷鍵底線、單按 `Alt` 待命）。
    alt: menu::AltState,
}

impl MapView {
    fn new(start: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = MapView {
            map: MindMap::new(Document::new_blank()),
            focus: cx.focus_handle(),
            origin: (0.0, 0.0),
            viewport: Bounds::default(),
            edit: None,
            gesture: Gesture::None,
            wheel_accum: 0.0,
            menu: None,
            last_clip: None,
            needs_layout: true,
            line_height: (FONT_PX * 1.2).ceil(),
            hover_node: false,
            add_hint: None,
            add_dismissed: None,
            add_mouse: Point::default(),
            overlay: None,
            search: None,
            notice: None,
            notice_count: 0,
            minimap_drag: false,
            alt: menu::AltState::Idle,
        };
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            entity
                .update(cx, |this, cx| {
                    let close = this.request_close(window, cx);
                    if close {
                        this.close_find_window(cx);
                    }
                    close
                })
                .unwrap_or(true)
        });
        cx.observe_window_activation(window, |this, window, cx| {
            this.alt = menu::AltState::Idle;
            this.hide_add_hint(cx);
            if window.is_window_active() {
                this.refresh_docs();
                this.needs_layout = true;
                this.check_cut(cx);
                cx.notify();
            } else if this.cancel_drag() {
                cx.notify();
            }
        })
        .detach();
        window.focus(&view.focus, cx);
        if let Some(path) = start {
            view.load_path(&path, window, cx);
        }
        view.update_title(window);
        view
    }

    // ---- 排版與座標 ----

    /// 100% 縮放下的字寬，和畫面繪製用同一個字型。
    fn text_width(window: &Window, s: &str) -> f32 {
        let run = TextRun {
            len: s.len(),
            font: font(FONT_FAMILY),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        f32::from(
            window
                .text_system()
                .shape_line(SharedString::from(s.to_string()), px(FONT_PX), &[run], None)
                .width,
        )
    }

    fn relayout(&mut self, window: &mut Window) {
        self.map
            .relayout(&mut |s: &str| Self::text_width(window, s), self.line_height);
        self.needs_layout = false;
        self.refresh_search();
        // 編輯對象不再畫在圖上時中止編輯。
        if let Some(s) = &self.edit
            && self.edit_rect(&s.kind).is_none()
        {
            self.edit = None;
        }
        self.clamp_origin();
    }

    fn ensure_layout(&mut self, window: &mut Window) {
        if self.needs_layout {
            self.relayout(window);
        }
    }

    fn view_size(&self) -> (f32, f32) {
        (
            f32::from(self.viewport.size.width),
            f32::from(self.viewport.size.height),
        )
    }

    /// 垂直置中位移（可視區比圖高時）。
    fn center_offset(&self) -> f32 {
        let (_, vh) = self.view_size();
        let gh = self.map.layout.height;
        if vh > gh {
            ((vh - gh) / 2.0).floor()
        } else {
            0.0
        }
    }

    /// 圖面原點在視窗座標中的位置。
    fn screen_origin(&self) -> Point<Pixels> {
        point(
            self.viewport.origin.x + px(self.origin.0),
            self.viewport.origin.y + px(self.origin.1 + self.center_offset()),
        )
    }

    fn to_graph(&self, p: Point<Pixels>) -> (f32, f32) {
        let o = self.screen_origin();
        (f32::from(p.x - o.x), f32::from(p.y - o.y))
    }

    /// 設定目標原點，像捲動區一樣限制在圖面範圍內（以畫面上的位置計算，含垂直置中）：
    /// 圖比視窗小的方向，整張圖留在視窗內；比視窗大的方向，最多捲到圖的邊緣再多 `PAN_OVERSCROLL`。
    fn set_origin(&mut self, x: f32, y: f32) {
        let (vw, vh) = self.view_size();
        let (gw, gh) = (self.map.layout.width, self.map.layout.height);
        let clamp = |pos: f32, g: f32, view: f32| {
            if g <= view {
                pos.clamp(0.0, view - g)
            } else {
                pos.clamp(view - g - PAN_OVERSCROLL, PAN_OVERSCROLL)
            }
        };
        let center = self.center_offset();
        let top = clamp(y + center, gh, vh);
        self.origin = (clamp(x, gw, vw), top - center);
    }

    fn clamp_origin(&mut self) {
        let (x, y) = self.origin;
        self.set_origin(x, y);
    }

    /// 捲動到對象方塊完整露出（外擴 12px）。
    fn ensure_visible_rect(&mut self, r: Rect) {
        let (vw, vh) = self.view_size();
        if vw <= 0.0 {
            return;
        }
        let r = r.inflate(ENSURE_VISIBLE_MARGIN);
        let cy = self.center_offset();
        let (mut x, mut y) = self.origin;
        if x + r.x < 0.0 {
            x = -r.x;
        } else if x + r.right() > vw {
            x = (vw - r.right()).max(-r.x);
        }
        if y + cy + r.y < 0.0 {
            y = -r.y - cy;
        } else if y + cy + r.bottom() > vh {
            y = (vh - r.bottom() - cy).max(-r.y - cy);
        }
        self.set_origin(x, y);
    }

    fn ensure_selection_visible(&mut self, window: &mut Window) {
        self.ensure_layout(window);
        if let Some(r) = self
            .map
            .selection()
            .and_then(|s| self.map.layout.box_of(s))
            .map(|b| b.rect)
        {
            self.ensure_visible_rect(r);
        }
    }

    // ---- 標題與狀態 ----

    fn update_title(&self, window: &mut Window) {
        let doc = &self.map.doc;
        let star = if doc.dirty { " *" } else { "" };
        window.set_window_title(&format!("{}{star} - MindMap", doc.display_name));
    }

    fn status_text(&self) -> String {
        let tree = self.map.doc.tree();
        let marks = self.map.marks();
        let sel = if !marks.is_empty() {
            format!("{} 個節點", marks.len())
        } else if let Some(s) = self.map.selection() {
            tree.path_names(s).join(" => ")
        } else {
            "（無）".to_string()
        };
        let filtered = if self.map.task_filter.is_all() {
            ""
        } else {
            "    已篩選"
        };
        format!(
            "節點：{}    層數：{}    選取：{}{filtered}",
            tree.node_count(),
            tree.height(),
            sel
        )
    }

    fn refresh_docs(&mut self) {
        let dir = self.map.doc.file_path.as_deref().map(docs::docs_dir);
        let found = docs::scan(dir.as_deref());
        if found != self.map.docs {
            self.map.docs = found;
            self.needs_layout = true;
        }
        self.forget_search_docs();
    }

    /// 改樹之後：多選規則、待剪下失效、重排、捲動、標題。
    fn after_edit(&mut self, e: Option<TreeEdited>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = e {
            self.edit = None;
            self.map.on_tree_edited(&e);
        }
        self.relayout(window);
        self.ensure_selection_visible(window);
        self.update_title(window);
        cx.notify();
    }

    /// 選取改變（不改樹）：重排、捲動。
    fn after_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.relayout(window);
        self.ensure_selection_visible(window);
        cx.notify();
    }

    // ---- 就地編輯（§8.3）----

    /// 編輯中的方塊（被改名的節點或佔位方塊）。
    fn edit_box(&self, kind: &EditKind) -> Option<&layout::LBox> {
        let layout = &self.map.layout;
        match kind {
            EditKind::Rename(n) | EditKind::Group { group: n, .. } => layout.box_of(*n),
            EditKind::Insert { .. } | EditKind::CreateChild { .. } => {
                layout.boxes.iter().find(|b| b.kind == BoxKind::Placeholder)
            }
        }
    }

    fn edit_rect(&self, kind: &EditKind) -> Option<Rect> {
        self.edit_box(kind).map(|b| b.rect)
    }

    fn start_edit(
        &mut self,
        kind: EditKind,
        text: &str,
        select_all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.relayout(window);
        let Some(rect) = self.edit_rect(&kind) else {
            self.map.placeholder = None;
            self.relayout(window);
            cx.notify();
            return;
        };
        self.ensure_visible_rect(rect);
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(true);
            state.set_editor_style(editor_style());
            // 編輯框的大小跟著文字長，不需要捲軸；捲軸出現時會蓋住文字、看起來像換行錯亂。
            state.set_scrollbar_renderer(Some(Rc::new(
                |_: EditorScrollbarContext, _: &mut Window, _: &mut App| Empty.into_any_element(),
            )));
            state.set_value(text.to_string(), window, cx);
            if select_all {
                state.select_all(window, cx);
            }
            state
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    if value.contains(['\n', '\r']) {
                        let fixed = value.replace("\r\n", " ").replace(['\r', '\n'], " ");
                        input.update(cx, |s, cx| s.set_value(fixed, window, cx));
                    }
                    cx.notify();
                }
                InputEvent::Blur => {
                    if this
                        .edit
                        .as_ref()
                        .is_some_and(|s| !s.warning_open && s.input == *input)
                    {
                        let input = input.clone();
                        cx.defer_in(window, move |this, window, cx| {
                            if this.edit.as_ref().is_some_and(|s| s.input == input) {
                                this.commit_edit(false, window, cx);
                            }
                        });
                    }
                }
                _ => {}
            },
        );
        input.update(cx, |s, cx| s.focus(window, cx));
        self.edit = Some(EditSession {
            kind,
            input,
            warning_open: false,
            _subs: vec![sub],
        });
        cx.notify();
    }

    /// 套用並關閉編輯框。`interactive` 為按 Enter；回傳 false 表示編輯框仍開著（名稱含 `|`）。
    fn commit_edit(
        &mut self,
        interactive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.edit.take() else {
            return true;
        };
        let text = normalize_name(session.input.read(cx).value().as_ref());
        if text.contains('|') && interactive {
            let title = match session.kind {
                EditKind::Insert { .. } => "插入",
                EditKind::CreateChild { .. } => "建立子節點",
                EditKind::Rename(_) => "重新命名",
                EditKind::Group { .. } => "群組",
            };
            let input = session.input.clone();
            self.edit = Some(EditSession {
                warning_open: true,
                ..session
            });
            self.alert(
                title,
                "節點名稱不可含有 '|' 字元。",
                window,
                cx,
                move |this, window, cx| {
                    if let Some(s) = this.edit.as_mut().filter(|s| s.input == input) {
                        s.warning_open = false;
                        input.update(cx, |st, cx| {
                            st.focus(window, cx);
                            st.select_all(window, cx);
                        });
                    }
                },
            );
            return false;
        }
        let valid = !text.is_empty() && !text.contains('|');
        let doc = &mut self.map.doc;
        let edited = match &session.kind {
            _ if !valid => None,
            EditKind::Insert {
                parent,
                position,
                task,
            } => doc.insert_with(*parent, *position, &text, *task),
            EditKind::CreateChild { parent } => doc.create_child(*parent, &text),
            EditKind::Rename(n) => doc.rename(*n, &text),
            EditKind::Group { group, .. } => doc.name_group(*group, &text),
        };
        self.map.placeholder = None;
        let applied = edited.is_some();
        if !applied && let EditKind::Group { group, prev_marks } = &session.kind {
            let keep = valid && self.map.doc.tree().name(*group) == text;
            if !keep && let Some(e) = self.map.doc.cancel_group() {
                self.map.on_tree_edited(&e);
                let tree = self.map.doc.tree();
                let restored: Vec<NodeId> = prev_marks
                    .iter()
                    .copied()
                    .filter(|&n| tree.contains(n))
                    .collect();
                self.map.set_marks(restored);
            }
        }
        if let Some(e) = edited {
            self.map.on_tree_edited(&e);
        }
        window.focus(&self.focus, cx);
        self.relayout(window);
        self.ensure_selection_visible(window);
        self.update_title(window);
        cx.notify();
        true
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.edit.take() else {
            return;
        };
        self.map.placeholder = None;
        if let EditKind::Group { prev_marks, .. } = session.kind
            && let Some(e) = self.map.doc.cancel_group()
        {
            self.map.on_tree_edited(&e);
            let tree = self.map.doc.tree();
            let restored: Vec<NodeId> = prev_marks
                .into_iter()
                .filter(|&n| tree.contains(n))
                .collect();
            self.map.set_marks(restored);
            self.update_title(window);
        }
        window.focus(&self.focus, cx);
        self.relayout(window);
        cx.notify();
    }

    // ---- 對話框 ----

    fn alert(
        &mut self,
        title: &str,
        message: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.ask(
            PromptLevel::Warning,
            title,
            message,
            &["確定"],
            window,
            cx,
            move |this, _, w, cx| then(this, w, cx),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &mut self,
        level: PromptLevel,
        title: &str,
        message: &str,
        buttons: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let buttons: Vec<PromptButton> = buttons
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let label = SharedString::from(b.to_string());
                if i == 0 {
                    PromptButton::Ok(label)
                } else if *b == "取消" || *b == "否" && buttons.len() == 2 {
                    PromptButton::Cancel(label)
                } else {
                    PromptButton::Other(label)
                }
            })
            .collect();
        let rx = window.prompt(level, title, Some(message), &buttons, cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await.unwrap_or(usize::MAX);
            let _ = this.update_in(cx, |this, window, cx| then(this, answer, window, cx));
        })
        .detach();
    }

    // ---- 指令 ----

    /// 對象（右鍵選單的 target 或選取節點）。
    fn subject(&self, target: Option<NodeId>) -> Option<NodeId> {
        target
            .or(self.map.selection())
            .filter(|&n| self.map.doc.tree().contains(n))
    }

    /// 動作的對象：target 在多選裡就是頂層多選，否則只有 target；沒有 target 時用 EditTargets。
    fn objects(&self, target: Option<NodeId>) -> Vec<NodeId> {
        match target {
            Some(t) if self.map.is_marked(t) => self.map.top_marks(),
            Some(t) => vec![t],
            None => self.map.edit_targets(),
        }
    }

    /// 切換待辦狀態／節點樣式／展開的對象：target 在多選裡（或沒有 target 而有多選）時是全部多選
    /// （不只頂層，推算父節點和它的子節點可以一起選），否則是 target 或選取節點。
    pub(super) fn marked_objects(&self, target: Option<NodeId>) -> Vec<NodeId> {
        let marks = self.map.marks();
        match target {
            Some(t) if self.map.is_marked(t) => marks,
            Some(t) => vec![t],
            None if !marks.is_empty() => marks,
            None => self.map.selection().into_iter().collect(),
        }
    }

    /// 執行選單項目：一般指令等選單關閉後才執行（§8.7）；切換篩選的項目不關選單。
    fn run_from_menu(
        &mut self,
        cmd: Cmd,
        target: Option<NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = self.menu.take();
        if cmd.keeps_menu_open() {
            self.run(cmd, target, window, cx);
            self.menu = menu.map(|m| m.refreshed(self, cx));
        } else {
            cx.defer_in(window, move |this, window, cx| {
                this.run(cmd, target, window, cx)
            });
        }
        cx.notify();
    }

    pub fn run(
        &mut self,
        cmd: Cmd,
        target: Option<NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        // 公開指令前先以非互動模式套用編輯。
        if !matches!(cmd, Cmd::ToggleMark) {
            self.commit_edit(false, window, cx);
        }
        self.ensure_layout(window);
        match cmd {
            Cmd::New => self.confirm_unsaved(window, cx, |this, window, cx| {
                this.load_document(Document::new_blank(), &HashSet::new(), window, cx);
            }),
            Cmd::Open => self.open_dialog(window, cx),
            Cmd::Save => self.save(false, window, cx, |_, _, _, _| {}),
            Cmd::SaveAs => self.save(true, window, cx, |_, _, _, _| {}),
            Cmd::OpenRecent(i) => {
                if let Some(path) = recent::load().into_iter().nth(i) {
                    self.confirm_unsaved(window, cx, move |this, window, cx| {
                        this.load_path(&path, window, cx)
                    });
                }
            }
            Cmd::ClearRecent => recent::clear(),
            Cmd::Exit => self.close_window(window, cx),
            Cmd::Import(kind) => self.import(kind, window, cx),
            Cmd::ExportOutline => self.export_outline(None, window, cx),
            Cmd::ExportCsv => self.export_csv(None, window, cx),
            Cmd::ExportText => self.export_text(None, window, cx),
            Cmd::ExportImage => self.export_image(true, None, window, cx),
            Cmd::ExportHtml => self.export_html(None, window, cx),
            Cmd::ExportMarkdown => self.export_markdown(None, window, cx),
            Cmd::ExportTreeText => {
                let part = Some(self.objects(target)).filter(|n| !n.is_empty());
                self.export_text(part, window, cx);
            }
            Cmd::ExportSelection(kind) => {
                let part = Some(self.objects(target)).filter(|n| !n.is_empty());
                if part.is_some() {
                    match kind {
                        menu::Export::Outline => self.export_outline(part, window, cx),
                        menu::Export::Text => self.export_text(part, window, cx),
                        menu::Export::Csv => self.export_csv(part, window, cx),
                        menu::Export::Image => self.export_image(true, part, window, cx),
                        menu::Export::Html => self.export_html(part, window, cx),
                        menu::Export::Markdown => self.export_markdown(part, window, cx),
                    }
                }
            }
            Cmd::SaveImage => self.export_image(false, None, window, cx),
            Cmd::Undo | Cmd::Redo => {
                let e = if cmd == Cmd::Undo {
                    self.map.doc.undo()
                } else {
                    self.map.doc.redo()
                };
                if e.is_none() {
                    self.map.select(self.map.selection());
                }
                self.after_edit(e, window, cx);
            }
            Cmd::Copy => self.copy(target, false, cx),
            Cmd::Cut => {
                self.copy(target, true, cx);
                self.relayout(window);
                cx.notify();
            }
            Cmd::CopyPath => self.copy_path(target, cx),
            Cmd::Paste(mode) => self.paste(mode, target, window, cx),
            Cmd::Reorder(how) => {
                let primary = self.map.selection();
                let e = self
                    .map
                    .reorder_target(how)
                    .and_then(|(nodes, parent, pos)| {
                        self.map.doc.move_nodes(&nodes, parent, pos, primary)
                    });
                self.after_edit(e, window, cx);
            }
            Cmd::Delete => self.delete(target, window, cx),
            Cmd::Find => self.show_search(find_window::Mode::Find, window, cx),
            Cmd::Replace => self.show_search(find_window::Mode::Replace, window, cx),
            Cmd::SelectAll => {
                self.map.select_all();
                cx.notify();
            }
            Cmd::InsertAfter | Cmd::InsertBefore => {
                let Some(r) = self.subject(target) else {
                    return;
                };
                if !self.map.is_drawn(r) {
                    return;
                }
                self.map.select(Some(r));
                let parent = self.map.doc.tree().parent(r).unwrap_or(ROOT);
                let n = self.map.doc.tree().sibling_number(r);
                let position = if cmd == Cmd::InsertAfter { n } else { n - 1 };
                // 參考節點是 TaskNode 時，新兄弟是 To Do。
                let task = self.map.doc.tree().task(r).map(|_| TaskState::ToDo);
                self.map.placeholder = Some((parent, position));
                self.start_edit(
                    EditKind::Insert {
                        parent,
                        position,
                        task,
                    },
                    "",
                    false,
                    window,
                    cx,
                );
            }
            Cmd::InsertChild => {
                let Some(r) = self.subject(target) else {
                    return;
                };
                if !self.map.is_drawn(r) {
                    return;
                }
                let kids = self.map.doc.tree().children(r).to_vec();
                if let Some(&last) = kids.last() {
                    self.map.set_expanded(r, true);
                    self.map.select(Some(last));
                    self.map.placeholder = Some((r, kids.len()));
                    self.start_edit(
                        EditKind::Insert {
                            parent: r,
                            position: kids.len(),
                            task: None,
                        },
                        "",
                        false,
                        window,
                        cx,
                    );
                } else {
                    self.map.select(Some(r));
                    self.map.placeholder = Some((r, 0));
                    self.start_edit(EditKind::CreateChild { parent: r }, "", false, window, cx);
                }
            }
            Cmd::Rename => {
                let Some(r) = self.subject(target) else {
                    return;
                };
                if self.map.is_drawn(r) {
                    let name = self.map.doc.tree().name(r).to_string();
                    self.start_edit(EditKind::Rename(r), &name, true, window, cx);
                }
            }
            Cmd::Group => {
                let nodes = self.objects(target);
                let prev_marks = self.map.marks();
                if let Ok(Some(e)) = self.map.doc.group(&nodes, "New Group") {
                    let group = e.nodes[0];
                    self.map.on_tree_edited(&e);
                    self.map.set_expanded(group, true);
                    self.map.clear_marks();
                    self.update_title(window);
                    self.start_edit(
                        EditKind::Group { group, prev_marks },
                        "New Group",
                        true,
                        window,
                        cx,
                    );
                }
            }
            Cmd::ToggleTask | Cmd::ToggleKind => {
                let nodes = self.marked_objects(target);
                let doc = &mut self.map.doc;
                let e = if cmd == Cmd::ToggleTask {
                    doc.toggle_task(&nodes)
                } else {
                    doc.toggle_kind(&nodes)
                };
                if e.is_some() {
                    self.after_edit(e, window, cx);
                }
            }
            Cmd::PreviewDoc => {
                if let Some(n) = self.subject(target) {
                    self.preview_doc(n, window, cx);
                }
            }
            Cmd::EditDoc => {
                if let Some(n) = self.subject(target) {
                    self.edit_doc(n, window, cx);
                }
            }
            Cmd::OpenExternal => {
                if let Some(n) = self.subject(target) {
                    self.open_external(n, window, cx);
                }
            }
            Cmd::DeleteDoc => {
                if let Some(n) = self.subject(target) {
                    self.delete_doc(n, window, cx);
                }
            }
            Cmd::ToggleFold => {
                self.map.reset_digits();
                let targets = self.marked_objects(target);
                if self.map.toggle_fold(&targets) {
                    self.after_select(window, cx);
                }
            }
            Cmd::ExpandAll | Cmd::CollapseAll => {
                let targets = self.objects(target);
                self.map.expand_all(&targets, cmd == Cmd::ExpandAll);
                self.relayout(window);
                if cmd == Cmd::ExpandAll {
                    self.ensure_selection_visible(window);
                }
                cx.notify();
            }
            Cmd::ToggleIndex => {
                self.map.show_index = !self.map.show_index;
                self.map.reset_digits();
                self.relayout(window);
                cx.notify();
            }
            Cmd::ToggleChildCount => {
                self.map.show_child_count = !self.map.show_child_count;
                self.relayout(window);
                cx.notify();
            }
            Cmd::ShowAllTasks | Cmd::HideAllTasks | Cmd::ToggleTaskFilter(_) => {
                let f = &mut self.map.task_filter;
                match cmd {
                    Cmd::ToggleTaskFilter(TaskState::ToDo) => f.todo = !f.todo,
                    Cmd::ToggleTaskFilter(TaskState::OnGoing) => f.ongoing = !f.ongoing,
                    Cmd::ToggleTaskFilter(TaskState::Done) => f.done = !f.done,
                    Cmd::HideAllTasks => {
                        *f = crate::layout::TaskFilter {
                            todo: false,
                            ongoing: false,
                            done: false,
                        }
                    }
                    _ => *f = Default::default(),
                }
                self.map.reset_digits();
                self.relayout(window);
                self.ensure_selection_visible(window);
                cx.notify();
            }
            Cmd::ZoomIn | Cmd::ZoomOut => {
                let z = if cmd == Cmd::ZoomIn {
                    self.map.zoom_in_value()
                } else {
                    self.map.zoom_out_value()
                };
                let c = self.viewport.center();
                self.zoom_to(z, c, window);
                cx.notify();
            }
            Cmd::ZoomReset => {
                self.map.zoom_percent = 100.0;
                self.relayout(window);
                self.origin = (0.0, 0.0);
                cx.notify();
            }
            Cmd::ZoomFit => {
                let l = &self.map.layout;
                let (w, h) = (l.width / l.scale, l.height / l.scale);
                let (vw, vh) = self.view_size();
                self.map.zoom_percent = ((vw / w).min(vh / h) * 100.0).floor().clamp(20.0, 500.0);
                self.relayout(window);
                self.origin = (0.0, 0.0);
                cx.notify();
            }
            Cmd::ToggleMark => {
                if let Some(s) = self.map.selection().filter(|&s| self.map.is_drawn(s)) {
                    self.map.toggle_mark(s);
                    cx.notify();
                }
            }
        }
    }

    /// 以縮放基準點不動的方式縮放（§9.1）。
    fn zoom_to(&mut self, percent: f32, anchor: Point<Pixels>, window: &mut Window) {
        let old_scale = self.map.layout.scale;
        let old = self.screen_origin();
        let (gx, gy) = self.to_graph(anchor);
        let gx = gx.clamp(0.0, self.map.layout.width);
        let gy = gy.clamp(0.0, self.map.layout.height);
        self.map.zoom_percent = percent.clamp(20.0, 500.0);
        self.relayout(window);
        let ratio = self.map.layout.scale / old_scale;
        let ax = f32::from(old.x) + gx;
        let ay = f32::from(old.y) + gy;
        let new_x = ax - gx * ratio - f32::from(self.viewport.origin.x);
        let new_y = ay - gy * ratio - f32::from(self.viewport.origin.y) - self.center_offset();
        self.set_origin(new_x, new_y);
    }

    // ---- 剪貼簿（§5.4、§8.6）----

    fn docs_dir(&self) -> Option<PathBuf> {
        self.map.doc.file_path.as_deref().map(docs::docs_dir)
    }

    fn copy(&mut self, target: Option<NodeId>, cut: bool, cx: &mut Context<Self>) {
        let nodes = self.objects(target);
        if nodes.is_empty() {
            return;
        }
        let tree = self.map.doc.tree();
        let tops = tree.top_level(&nodes);
        let snaps = tree.snapshots(&tops);
        let dir = self.docs_dir().map(|d| d.display().to_string());
        let native_text = native::write_subtrees(&snaps, dir.as_deref());
        let plain_tree = crate::tree::Tree::from_subtrees(&snaps);
        let text = csv::write(&plain_tree).unwrap_or_else(|_| tree_text::write(&plain_tree));
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
            text.clone(),
            native_text.clone(),
        ));
        self.last_clip = Some(LastClip {
            text: text.clone(),
            native: native_text,
        });
        self.map.cut = None;
        if cut {
            self.map.cut = Some(PendingCut {
                nodes: tops,
                clip_text: text,
            });
            self.map.clear_marks();
        }
        cx.notify();
    }

    fn copy_path(&mut self, target: Option<NodeId>, cx: &mut Context<Self>) {
        let nodes = match target {
            Some(t) if self.map.is_marked(t) => self.map.marks(),
            Some(t) => vec![t],
            None if !self.map.marks().is_empty() => self.map.marks(),
            None => self.map.selection().into_iter().collect(),
        };
        if nodes.is_empty() {
            return;
        }
        let paths = csv::paths_tree(self.map.doc.tree(), &nodes);
        if let Ok(text) = csv::write(&paths) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.map.cut = None;
        }
    }

    fn clipboard_text(&self, cx: &App) -> Option<String> {
        cx.read_from_clipboard().and_then(|c| c.text())
    }

    /// 剪貼簿的專用格式：(第一層快照, docs_dir)。
    fn clipboard_nodes(&self, cx: &App) -> Option<(Vec<Subtree>, Option<String>)> {
        let item = cx.read_from_clipboard()?;
        let native_text = item.metadata().cloned().or_else(|| {
            let text = item.text()?;
            self.last_clip
                .as_ref()
                .filter(|c| c.text == text)
                .map(|c| c.native.clone())
        })?;
        let parsed = native::parse(&native_text, false).ok()?;
        (!parsed.roots.is_empty()).then_some((parsed.roots, parsed.docs_dir))
    }

    fn check_cut(&mut self, cx: &mut Context<Self>) {
        if self.map.cut.is_some() {
            let text = self.clipboard_text(cx);
            if !self.map.cut_valid(text.as_deref()) {
                self.needs_layout = true;
                cx.notify();
            }
        }
    }

    /// 剪貼簿有沒有東西可貼。純文字只看是不是空白，不在建選單時解析整份內容。
    pub fn can_paste(&self, cx: &App) -> bool {
        self.clipboard_nodes(cx).is_some()
            || self
                .clipboard_text(cx)
                .is_some_and(|t| !t.trim().is_empty())
    }

    fn paste(
        &mut self,
        mode: PasteMode,
        target: Option<NodeId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.check_cut(cx);
        let dest = match target {
            Some(t) => {
                let tree = self.map.doc.tree();
                match mode.child_position(tree, t) {
                    Some(position) => Some((t, position)),
                    None => {
                        let n = tree.sibling_number(t);
                        tree.parent(t)
                            .map(|p| (p, if mode == PasteMode::After { n } else { n - 1 }))
                    }
                }
            }
            None => self.map.paste_target(mode),
        };
        let Some((parent, position)) = dest else {
            return;
        };
        if self.map.cut.is_some() {
            if self.map.in_cut_subtree(parent) {
                return;
            }
            let nodes = self
                .map
                .cut
                .as_ref()
                .map(|c| c.nodes.clone())
                .unwrap_or_default();
            let noop = self
                .map
                .doc
                .move_target(&nodes, parent, position)
                .is_some_and(|(_, _, n)| n);
            let e = if noop {
                None
            } else {
                self.map.doc.move_nodes(&nodes, parent, position, None)
            };
            if noop || e.is_some() {
                self.map.cut = None;
                cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                self.last_clip = None;
            }
            self.after_edit(e, window, cx);
            return;
        }
        let Some((roots, src_dir)) = self.clipboard_nodes(cx) else {
            self.paste_text(parent, position, window, cx);
            return;
        };
        if let Some((e, map)) = self.map.doc.paste(parent, position, &roots, None) {
            self.after_edit(Some(e), window, cx);
            self.copy_docs(src_dir.map(PathBuf::from), &map, window, cx);
        }
    }

    /// 把剪貼簿的純文字解析成樹再貼上（§5.4）；略過的內容貼完才告知，不滿意可以復原。
    fn paste_text(
        &mut self,
        parent: NodeId,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(text) = self.clipboard_text(cx).filter(|t| !t.trim().is_empty()) else {
            return;
        };
        let (tree, warnings) = paste_text::parse(&text);
        let roots = tree.snapshots(tree.children(ROOT));
        if let Some((e, _)) = self.map.doc.paste(parent, position, &roots, None) {
            // 整棵展開：貼進來的文字要直接看得到全部內容。
            self.map.expand_all(&e.nodes, true);
            self.after_edit(Some(e), window, cx);
        }
        let mut message = warnings.joined();
        if roots.is_empty() && message.is_empty() {
            message = "沒有可貼上的節點。".into();
        }
        if !message.is_empty() {
            self.alert("貼上", &message, window, cx, |_, _, _| {});
        }
    }

    /// 貼上與拖曳複製共用的文件複製流程（§10.9）。
    fn copy_docs(
        &mut self,
        src: Option<PathBuf>,
        map: &[(crate::tree::Uid, crate::tree::Uid)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let report = docs::copy_for_paste(src.as_deref(), self.docs_dir().as_deref(), map);
        if !report.copied.is_empty() {
            self.map.docs.extend(report.copied.iter().copied());
            self.forget_search_docs();
            self.relayout(window);
            cx.notify();
        }
        if let Some(w) = report.warning() {
            self.alert("貼上", &w, window, cx, |_, _, _| {});
        }
    }

    fn delete(&mut self, target: Option<NodeId>, window: &mut Window, cx: &mut Context<Self>) {
        let nodes = self.objects(target);
        if nodes.is_empty() {
            return;
        }
        let tree = self.map.doc.tree();
        let mut message = if nodes.len() == 1 {
            format!(
                "是否要刪除「{}」？\n\n路徑：\n  {}",
                tree.name(nodes[0]),
                tree.path_names(nodes[0]).join(" > ")
            )
        } else {
            format!("是否要刪除已選取的 {} 個節點？", nodes.len())
        };
        if nodes.iter().any(|&n| tree.has_children(n)) {
            message.push_str("\n底下的子節點也會一起刪除。");
        }
        self.ask(
            PromptLevel::Warning,
            "刪除",
            &message,
            &["是", "否"],
            window,
            cx,
            move |this, answer, window, cx| {
                if answer != 0 {
                    return;
                }
                let alive: Vec<NodeId> = nodes
                    .iter()
                    .copied()
                    .filter(|&n| this.map.doc.tree().contains(n))
                    .collect();
                if alive.is_empty() {
                    return;
                }
                let e = this.map.doc.delete(&alive);
                this.after_edit(e, window, cx);
            },
        );
    }

    /// 刪除節點文件（§10.9）：確認後把文件檔移到資源回收筒，節點本身不動。
    fn delete_doc(&mut self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let tree = self.map.doc.tree();
        let Some(uid) = tree.uid(node).filter(|u| self.map.docs.contains(u)) else {
            return;
        };
        let Some(dir) = self.docs_dir() else { return };
        let message = format!(
            "是否要刪除「{}」的文件？\n\n文件會移到資源回收筒。",
            tree.name(node)
        );
        self.ask(
            PromptLevel::Warning,
            "刪除文件",
            &message,
            &["是", "否"],
            window,
            cx,
            move |this, answer, window, cx| {
                if answer != 0 {
                    return;
                }
                match docs::delete_doc(&dir, uid) {
                    Ok(()) => {
                        this.map.docs.remove(&uid);
                        this.forget_search_docs();
                        this.relayout(window);
                        cx.notify();
                    }
                    Err(msg) => this.alert("刪除文件", &msg, window, cx, |_, _, _| {}),
                }
            },
        );
    }

    // ---- 滑鼠（§8.1）----

    fn graph_hit(&self, p: Point<Pixels>) -> (Option<NodeId>, Option<Icon>) {
        let (x, y) = self.to_graph(p);
        let l = &self.map.layout;
        if let Some(n) = l.hit_expander(x, y) {
            return (Some(n), Some(Icon::Expander(n)));
        }
        if let Some(n) = l.hit_doc_icon(x, y) {
            return (Some(n), Some(Icon::Doc(n)));
        }
        if let Some(n) = l.hit_check(x, y) {
            return (Some(n), Some(Icon::Check(n)));
        }
        let node = l
            .hit_box(x, y)
            .filter(|b| b.kind == BoxKind::Normal)
            .and_then(|b| b.node);
        (node, None)
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.alt = menu::AltState::Idle;
        self.menu = None;
        let editing = self.edit.is_some();
        match e.button {
            MouseButton::Left => {
                if e.modifiers.shift && !editing {
                    self.gesture = Gesture::Pan {
                        start_mouse: e.position,
                        start_origin: self.origin,
                        right: false,
                    };
                    return;
                }
                if editing {
                    self.commit_edit(false, window, cx);
                    return;
                }
                window.focus(&self.focus, cx);
                self.check_cut(cx);
                // 放開才新增：按下時就開編輯框的話，焦點會被這一下按鍵搶回畫布。
                if let Some(hint) = self.add_hint_at(e.position).filter(|h| h.hot.is_some()) {
                    self.gesture = Gesture::Add(hint);
                    cx.notify();
                    return;
                }
                let (node, icon) = self.graph_hit(e.position);
                self.gesture = Gesture::Press {
                    pos: e.position,
                    node,
                    ctrl: e.modifiers.control,
                    icon,
                };
            }
            MouseButton::Right => {
                if editing {
                    self.commit_edit(false, window, cx);
                    return;
                }
                self.gesture = Gesture::RightPress {
                    pos: e.position,
                    zoomed: false,
                };
            }
            _ => {}
        }
        cx.notify();
    }

    /// 重算游標附近的新增圓標；`over` 表示游標在畫布上，沒有被小地圖、選單或視窗蓋住。
    fn update_add_hint(&mut self, e: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        if e.position == self.add_mouse {
            return;
        }
        self.add_mouse = e.position;
        let idle = over
            && matches!(self.gesture, Gesture::None)
            && e.pressed_button.is_none()
            && !e.modifiers.modified()
            && self.edit.is_none()
            && self.menu.is_none()
            && self.overlay.is_none();
        let (x, y) = self.to_graph(e.position);
        let current = self.add_hint.map(|h| h.node);
        let mut hint = self.map.add_hint(x, y, current).filter(|_| idle);
        if hint.is_some() && hint.map(|h| h.node) == self.add_dismissed {
            hint = None;
        } else {
            self.add_dismissed = None;
        }
        if hint != self.add_hint {
            self.add_hint = hint;
            cx.notify();
        }
    }

    /// 圓標正浮現時，游標在 `p` 指著哪一個。
    fn add_hint_at(&self, p: Point<Pixels>) -> Option<AddHint> {
        let node = self.add_hint?.node;
        let (x, y) = self.to_graph(p);
        self.map
            .add_hint(x, y, Some(node))
            .filter(|h| h.node == node)
    }

    /// 收起新增圓標，滑鼠再移動才會浮現。
    fn hide_add_hint(&mut self, cx: &mut Context<Self>) {
        if self.add_hint.take().is_some() {
            cx.notify();
        }
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        // 按著圓標時維持原樣，放開才決定要不要新增。
        if let Gesture::Add(hint) = self.gesture {
            if e.pressed_button == Some(MouseButton::Left) {
                let hot = self.add_hint_at(e.position).and_then(|h| h.hot);
                self.add_hint = Some(AddHint {
                    hot: hot.filter(|_| hot == hint.hot),
                    ..hint
                });
                cx.notify();
                return;
            }
            // 在視窗外放開而沒收到放開事件：當作取消。
            self.gesture = Gesture::None;
        }
        self.update_add_hint(e, over, cx);
        let beyond = |a: Point<Pixels>, b: Point<Pixels>| {
            f32::from((a.x - b.x).abs()) > DRAG_THRESHOLD
                || f32::from((a.y - b.y).abs()) > DRAG_THRESHOLD
        };
        match std::mem::replace(&mut self.gesture, Gesture::None) {
            Gesture::Press {
                pos,
                node,
                ctrl,
                icon,
            } if e.pressed_button == Some(MouseButton::Left) => {
                if !beyond(pos, e.position) || icon.is_some() {
                    self.gesture = Gesture::Press {
                        pos,
                        node,
                        ctrl,
                        icon,
                    };
                    return;
                }
                match node {
                    Some(n) => {
                        let moving = self.map.drag_nodes(n);
                        let tree = self.map.doc.tree();
                        let subtree = moving
                            .iter()
                            .flat_map(|&m| std::iter::once(m).chain(tree.descendants(m)))
                            .collect();
                        let (x, y) = self.to_graph(pos);
                        let scale = self.map.layout.scale;
                        self.gesture = Gesture::Drag(DragState {
                            moving,
                            subtree: Rc::new(subtree),
                            held: n,
                            grab: (x / scale, y / scale),
                            pos: e.position,
                            drop: None,
                            active: false,
                            copy: e.modifiers.control,
                        });
                        self.update_drag(e.position, e.modifiers.control);
                    }
                    None => {
                        let start = self.to_graph(pos);
                        let base = if ctrl {
                            self.map.seed_marks()
                        } else {
                            Vec::new()
                        };
                        self.gesture = Gesture::Marquee {
                            start,
                            current: self.to_graph(e.position),
                            base,
                        };
                        self.update_marquee();
                    }
                }
                cx.notify();
            }
            // 在視窗外放開而沒收到放開事件：當作取消。
            Gesture::Drag(_) if e.pressed_button != Some(MouseButton::Left) => cx.notify(),
            Gesture::Drag(d) => {
                self.gesture = Gesture::Drag(d);
                self.autoscroll(e.position);
                self.update_drag(e.position, e.modifiers.control);
                cx.notify();
            }
            Gesture::Marquee { start, base, .. } => {
                self.autoscroll(e.position);
                self.gesture = Gesture::Marquee {
                    start,
                    current: self.to_graph(e.position),
                    base,
                };
                self.update_marquee();
                cx.notify();
            }
            Gesture::Pan {
                start_mouse,
                start_origin,
                right,
            } => {
                let d = e.position - start_mouse;
                self.set_origin(
                    start_origin.0 + f32::from(d.x),
                    start_origin.1 + f32::from(d.y),
                );
                self.gesture = Gesture::Pan {
                    start_mouse,
                    start_origin,
                    right,
                };
                cx.notify();
            }
            Gesture::RightPress { pos, zoomed } => {
                if e.pressed_button == Some(MouseButton::Right) && beyond(pos, e.position) {
                    self.gesture = Gesture::Pan {
                        start_mouse: pos,
                        start_origin: self.origin,
                        right: true,
                    };
                } else {
                    self.gesture = Gesture::RightPress { pos, zoomed };
                }
            }
            Gesture::ResizeList { start } => {
                // 在視窗外放開而沒收到放開事件：到此為止。
                if e.pressed_button == Some(MouseButton::Left) {
                    self.gesture = Gesture::ResizeList { start };
                    self.resize_list(start, f32::from(e.position.y));
                }
                cx.notify();
            }
            other => {
                self.gesture = other;
                let hover = self.graph_hit(e.position).0.is_some();
                if hover != self.hover_node {
                    self.hover_node = hover;
                    cx.notify();
                }
            }
        }
    }

    /// 拖到視窗外時往那個方向捲動「超出的距離」，只捲到圖的邊緣剛好露出。
    fn autoscroll(&mut self, p: Point<Pixels>) {
        let b = self.viewport;
        let (x, y) = (f32::from(p.x), f32::from(p.y));
        let (left, top) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (right, bottom) = (
            left + f32::from(b.size.width),
            top + f32::from(b.size.height),
        );
        let (vw, vh) = self.view_size();
        let (gw, gh) = (self.map.layout.width, self.map.layout.height);
        let (mut ox, mut oy) = self.origin;
        if x < left {
            ox = (ox + (left - x)).min(0.0f32.max(ox));
        } else if x > right {
            ox = (ox - (x - right)).max((vw - gw).min(ox));
        }
        if y < top {
            oy = (oy + (top - y)).min(0.0f32.max(oy));
        } else if y > bottom {
            oy = (oy - (y - bottom)).max((vh - gh).min(oy));
        }
        self.origin = (ox, oy);
    }

    fn update_marquee(&mut self) {
        let Gesture::Marquee {
            start,
            current,
            base,
        } = &self.gesture
        else {
            return;
        };
        let r = Rect::new(
            start.0.min(current.0),
            start.1.min(current.1),
            (start.0 - current.0).abs(),
            (start.1 - current.1).abs(),
        );
        let hits: Vec<NodeId> = self
            .map
            .layout
            .boxes
            .iter()
            .filter(|b| b.kind == BoxKind::Normal && b.rect.intersects(&r))
            .filter_map(|b| b.node)
            .collect();
        let marks: Vec<NodeId> = base.iter().copied().chain(hits).collect();
        self.map.set_marks(marks);
    }

    /// 依游標位置重找最近的落點。
    fn update_drag(&mut self, p: Point<Pixels>, copy: bool) {
        let (x, y) = self.to_graph(p);
        let Gesture::Drag(d) = &mut self.gesture else {
            return;
        };
        d.pos = p;
        d.copy = copy;
        d.drop = self.map.nearest_drop(x, y, &d.moving, copy);
        d.active = d.drop.is_some_and(|z| z.reached(x, y));
    }

    /// 取消拖曳；沒有在拖曳時回傳 false。
    fn cancel_drag(&mut self) -> bool {
        let dragging = matches!(self.gesture, Gesture::Drag(_));
        if dragging {
            self.gesture = Gesture::None;
        }
        dragging
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.gesture, Gesture::None) {
            Gesture::Press {
                node, ctrl, icon, ..
            } if e.button == MouseButton::Left => {
                match icon {
                    Some(Icon::Expander(n)) => {
                        self.map.toggle_expanded(n);
                        self.relayout(window);
                    }
                    Some(Icon::Doc(n)) => self.preview_doc(n, window, cx),
                    // 規則同 Ctrl+T，只切換這一個節點；推算父節點點了沒反應。
                    Some(Icon::Check(n)) => {
                        let e = self.map.doc.toggle_task(&[n]);
                        if e.is_some() {
                            self.after_edit(e, window, cx);
                        }
                    }
                    None => match node {
                        Some(n) if ctrl => self.map.toggle_mark(n),
                        Some(n) => {
                            self.map.click_node(n);
                            self.after_select(window, cx);
                        }
                        None if ctrl => {}
                        None => {
                            self.map.clear_selection();
                            self.relayout(window);
                        }
                    },
                }
                cx.notify();
            }
            Gesture::Drag(d) if e.button == MouseButton::Left => {
                // 以放開當下的位置與 Ctrl 為準。
                self.gesture = Gesture::Drag(d);
                self.update_drag(e.position, e.modifiers.control);
                if let Gesture::Drag(d) = std::mem::replace(&mut self.gesture, Gesture::None) {
                    self.finish_drag(d, window, cx);
                }
            }
            Gesture::Add(hint) if e.button == MouseButton::Left => {
                let reached = self.add_hint_at(e.position) == Some(hint);
                self.hide_add_hint(cx);
                if let Some(side) = hint.hot.filter(|_| reached) {
                    let cmd = match side {
                        AddSide::Before => Cmd::InsertBefore,
                        AddSide::Child => Cmd::InsertChild,
                        AddSide::After => Cmd::InsertAfter,
                    };
                    self.map.clear_marks();
                    self.run(cmd, Some(hint.node), window, cx);
                }
            }
            Gesture::Marquee { .. } => cx.notify(),
            Gesture::Pan { right, .. } => {
                let _ = right;
                cx.notify();
            }
            Gesture::RightPress { pos, zoomed } if e.button == MouseButton::Right => {
                if !zoomed {
                    self.open_context_menu(pos, cx);
                }
            }
            other => self.gesture = other,
        }
    }

    fn finish_drag(&mut self, d: DragState, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(to) = d.drop.filter(|_| d.active) else {
            return;
        };
        let Some(uids) = self.map.drop_nodes(&d.moving, d.held, &to, d.copy) else {
            return;
        };
        self.after_edit(None, window, cx);
        if d.copy {
            let dir = self.docs_dir();
            self.copy_docs(dir, &uids, window, cx);
        }
    }

    fn scroll_wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hide_add_hint(cx);
        let dy = match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y),
            ScrollDelta::Lines(l) => l.y * WHEEL_NOTCH,
        };
        let right_held = matches!(
            self.gesture,
            Gesture::RightPress { .. } | Gesture::Pan { right: true, .. }
        );
        if e.modifiers.control || right_held {
            self.commit_edit(false, window, cx);
            self.wheel_accum += dy;
            while self.wheel_accum.abs() >= WHEEL_NOTCH {
                let up = self.wheel_accum > 0.0;
                self.wheel_accum -= WHEEL_NOTCH.copysign(self.wheel_accum);
                let z = if up {
                    self.map.zoom_in_value()
                } else {
                    self.map.zoom_out_value()
                };
                self.zoom_to(z, e.position, window);
            }
            match &mut self.gesture {
                Gesture::RightPress { zoomed, .. } => *zoomed = true,
                Gesture::Pan {
                    start_mouse,
                    start_origin,
                    ..
                } => {
                    *start_mouse = e.position;
                    *start_origin = self.origin;
                }
                Gesture::Drag(_) => self.update_drag(e.position, e.modifiers.control),
                _ => {}
            }
            cx.notify();
            return;
        }
        self.wheel_accum = 0.0;
        let (dx, dy) = match e.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => (l.x * 40.0, l.y * 40.0),
        };
        let (dx, dy) = if e.modifiers.shift {
            (dy, 0.0)
        } else {
            (dx, dy)
        };
        let (vw, vh) = self.view_size();
        let (gw, gh) = (self.map.layout.width, self.map.layout.height);
        let (ox, oy) = self.origin;
        // 一般捲動只在可捲動範圍內，已經平移到範圍外時不再往外。
        let nx = (ox + dx).clamp((vw - gw).min(0.0).min(ox), 0.0f32.max(ox));
        let ny = (oy + dy).clamp((vh - gh).min(0.0).min(oy), 0.0f32.max(oy));
        self.origin = (nx, ny);
        self.update_drag(e.position, e.modifiers.control);
        cx.notify();
    }

    fn open_context_menu(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (node, icon) = self.graph_hit(pos);
        let node = node.or(match icon {
            Some(Icon::Expander(n) | Icon::Doc(n) | Icon::Check(n)) => Some(n),
            None => None,
        });
        let (x, y) = self.to_graph(pos);
        let on_box = self.map.layout.hit_box(x, y).is_some() || icon.is_some();
        self.check_cut(cx);
        self.menu = Some(menu::OpenMenu::context(
            self,
            node.or(self.map.selection()),
            !on_box,
            pos,
            cx,
        ));
        cx.notify();
    }

    // ---- 鍵盤（§8.2）----

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let key = k.key.as_str();
        // 按任何鍵都收起新增圓標；Esc 只做這件事，而且同一個節點不會馬上又浮現。
        if let Some(hint) = self.add_hint {
            self.hide_add_hint(cx);
            if key == "escape" {
                if matches!(self.gesture, Gesture::Add(_)) {
                    self.gesture = Gesture::None;
                }
                self.add_dismissed = Some(hint.node);
                cx.stop_propagation();
                return;
            }
        }
        if self.overlay.is_some() {
            if self.doc_key(e, window, cx)
                || self.markdown_key(e, window, cx)
                || key == "escape" && self.close_overlay(window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if let menu::AltState::Held { other_key } = &mut self.alt {
            *other_key = true;
        }
        // Alt+字母開功能表列的選單。
        if let Some(i) = menu::bar_for_key(key, &m) {
            cx.stop_propagation();
            self.open_bar_by_key(i, window, cx);
            return;
        }
        // 單按 Alt 放開後待命：字母開對應選單，←→ 換標題，Enter／↓ 開反白的選單，其他鍵取消。
        if let menu::AltState::Armed(armed) = self.alt
            && self.menu.is_none()
        {
            cx.stop_propagation();
            self.alt = menu::AltState::Idle;
            let n = menu::BAR_COUNT;
            match key {
                "left" => self.alt = menu::AltState::Armed((armed + n - 1) % n),
                "right" => self.alt = menu::AltState::Armed((armed + 1) % n),
                "enter" | "down" | "space" => self.open_bar_by_key(armed, window, cx),
                _ if m.modified() => {}
                _ => {
                    if let Some(i) = menu::bar_for_mnemonic(key) {
                        self.open_bar_by_key(i, window, cx);
                    }
                }
            }
            cx.notify();
            return;
        }
        // 選單開著：方向鍵移動反白、Enter 執行、Esc 關閉、字母選便捷鍵，其他按鍵不處理。
        if let Some(open) = self.menu.as_mut() {
            cx.stop_propagation();
            let mut run = None;
            match key {
                "escape" if !open.escape() => self.menu = None,
                "escape" => {}
                "up" => open.move_highlight(-1),
                "down" => open.move_highlight(1),
                "left" if open.left() => {}
                "right" if open.right() => {}
                "left" | "right" => {
                    if let Some(b) = open.bar_index {
                        let n = menu::BAR_COUNT;
                        let next = if key == "left" {
                            (b + n - 1) % n
                        } else {
                            (b + 1) % n
                        };
                        self.menu = Some(menu::OpenMenu::bar(self, next, true, cx));
                    }
                }
                "enter" | "space" => run = open.activate(),
                _ if !m.control && !m.platform => run = open.mnemonic(key).flatten(),
                _ => {}
            }
            if let Some(cmd) = run
                && let Some(target) = self.menu.as_ref().map(|m| m.target)
            {
                self.run_from_menu(cmd, target, window, cx);
            }
            cx.notify();
            return;
        }
        if let Some(cmd) = app_shortcut(key, m) {
            cx.stop_propagation();
            self.run(cmd, None, window, cx);
            return;
        }
        if self.edit.is_some() {
            match key {
                "enter" => {
                    cx.stop_propagation();
                    self.commit_edit(true, window, cx);
                }
                "escape" => {
                    cx.stop_propagation();
                    self.cancel_edit(window, cx);
                }
                _ => {}
            }
            return;
        }
        if self.search_list_has_focus(window) {
            if !m.modified()
                && (key == "escape" && self.close_search_list(window, cx)
                    || self.search_list_key(key, window, cx))
            {
                cx.stop_propagation();
            }
            return;
        }
        if !self.focus.is_focused(window) {
            return;
        }
        // 按住空白鍵或 F 的自動重複不算：預覽關掉後不會馬上又打開，展開不會一直閃。
        if matches!(key, "space" | "f") && !m.modified() && e.is_held {
            cx.stop_propagation();
            return;
        }
        if self.canvas_key(key, m, window, cx) {
            cx.stop_propagation();
        }
    }

    /// 用鍵盤開功能表列第 `i` 個選單（顯示便捷鍵底線、反白第一項）。
    fn open_bar_by_key(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.alt = menu::AltState::Idle;
        self.commit_edit(false, window, cx);
        self.menu = Some(menu::OpenMenu::bar(self, i, true, cx));
        cx.notify();
    }

    /// 功能表要不要顯示便捷鍵底線：按住或單按 Alt，或選單是用鍵盤開的。
    fn show_menu_cues(&self) -> bool {
        self.alt.cues() || self.menu.as_ref().is_some_and(|m| m.keyboard)
    }

    fn on_modifiers(
        &mut self,
        e: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = e.modifiers;
        if m.modified() {
            self.hide_add_hint(cx);
        }
        let alt_only = m.alt && !m.control && !m.shift && !m.platform;
        let next = match self.alt {
            _ if alt_only && !matches!(self.alt, menu::AltState::Held { .. }) => {
                // 選單開著時按 Alt 關掉選單（同 WinForms）。
                if self.menu.take().is_some() || matches!(self.alt, menu::AltState::Armed(_)) {
                    menu::AltState::Held { other_key: true }
                } else {
                    menu::AltState::Held { other_key: false }
                }
            }
            menu::AltState::Held { other_key } if !m.alt => {
                if !other_key && self.menu.is_none() && !m.modified() {
                    menu::AltState::Armed(0)
                } else {
                    menu::AltState::Idle
                }
            }
            menu::AltState::Held { .. } if !alt_only => menu::AltState::Held { other_key: true },
            other => other,
        };
        if next != self.alt {
            self.alt = next;
            cx.notify();
        }
        if matches!(self.gesture, Gesture::Drag(_)) {
            let p = window.mouse_position();
            self.update_drag(p, e.modifiers.control);
            cx.notify();
        }
    }

    /// 畫布的按鍵；回傳 true 表示處理了。
    fn canvas_key(
        &mut self,
        key: &str,
        m: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ctrl = m.control;
        let shift = m.shift;
        let alt = m.alt;
        // 拖曳中只認 Esc：其他指令會改到正在拖的節點。
        if matches!(self.gesture, Gesture::Drag(_)) && key != "escape" {
            return true;
        }
        // MindMap 專屬。
        match (key, ctrl, shift, alt) {
            ("enter", true, false, false) => {
                self.run(Cmd::EditDoc, None, window, cx);
                return true;
            }
            ("enter", false, false, false) => {
                self.run(Cmd::InsertAfter, None, window, cx);
                return true;
            }
            ("a", true, false, false) => {
                self.run(Cmd::SelectAll, None, window, cx);
                return true;
            }
            // 空白鍵：選取節點有文件就預覽；沒有文件而有子節點就展開／收合。
            ("space", false, false, false) => {
                self.map.reset_digits();
                if self.map.selection().is_some_and(|n| self.has_doc(n)) {
                    self.run(Cmd::PreviewDoc, None, window, cx);
                } else if let Some(n) = self
                    .map
                    .selection()
                    .filter(|&n| self.map.doc.tree().has_children(n))
                {
                    self.map.toggle_expanded(n);
                    self.after_select(window, cx);
                }
                return true;
            }
            _ => {}
        }
        // Esc。
        if key == "escape" {
            self.map.reset_digits();
            if matches!(self.gesture, Gesture::Pan { .. }) {
                if let Gesture::Pan { start_origin, .. } =
                    std::mem::replace(&mut self.gesture, Gesture::None)
                {
                    self.set_origin(start_origin.0, start_origin.1);
                }
                cx.notify();
                return true;
            }
            if self.cancel_drag() {
                cx.notify();
                return true;
            }
            self.check_cut(cx);
            if self.map.cut.take().is_some() {
                cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
                self.last_clip = None;
                self.relayout(window);
                cx.notify();
                return true;
            }
            if self.escape_search(window, cx) {
                return true;
            }
            let did = self.map.clear_selection();
            if did {
                self.relayout(window);
                cx.notify();
            }
            return did;
        }
        // 編輯指令。
        let cmd = match (key, ctrl, shift, alt) {
            ("c", true, false, false) => Some(Cmd::Copy),
            ("c", true, true, false) => Some(Cmd::CopyPath),
            ("space", true, false, false) => Some(Cmd::ToggleMark),
            ("z", true, false, false) => Some(Cmd::Undo),
            ("y", true, false, false) | ("z", true, true, false) => Some(Cmd::Redo),
            ("x", true, false, false) => Some(Cmd::Cut),
            ("v", true, false, false) => Some(Cmd::Paste(PasteMode::After)),
            ("v", true, true, false) => Some(Cmd::Paste(PasteMode::Before)),
            ("v", true, false, true) => Some(Cmd::Paste(PasteMode::Child)),
            ("v", true, true, true) => Some(Cmd::Paste(PasteMode::ChildFirst)),
            ("up", false, false, true) => Some(Cmd::Reorder(Reorder::Up)),
            ("down", false, false, true) => Some(Cmd::Reorder(Reorder::Down)),
            ("home", false, false, true) => Some(Cmd::Reorder(Reorder::Top)),
            ("end", false, false, true) => Some(Cmd::Reorder(Reorder::Bottom)),
            ("delete", false, false, false) => Some(Cmd::Delete),
            ("delete", true, false, false) => Some(Cmd::DeleteDoc),
            ("f2", false, false, false) => Some(Cmd::Rename),
            ("f3", false, false, false) => Some(Cmd::ExportTreeText),
            ("i", true, false, false) => Some(Cmd::InsertAfter),
            ("i", true, true, false) => Some(Cmd::InsertBefore),
            ("g", true, false, false) => Some(Cmd::Group),
            ("f", false, false, false) => Some(Cmd::ToggleFold),
            ("t", true, false, false) => Some(Cmd::ToggleTask),
            ("t", true, true, false) => Some(Cmd::ToggleKind),
            ("enter", false, true, false) => Some(Cmd::InsertBefore),
            ("f10", false, true, false) | ("menu", false, false, false) => {
                if let Some(s) = self.map.selection().and_then(|s| self.map.layout.box_of(s)) {
                    let r = s.rect;
                    let o = self.screen_origin();
                    let pos = point(o.x + px(r.x + r.w / 2.0), o.y + px(r.bottom()));
                    let target = self.map.selection();
                    self.check_cut(cx);
                    self.menu = Some(menu::OpenMenu::context(self, target, false, pos, cx));
                    cx.notify();
                }
                return true;
            }
            _ => None,
        };
        if let Some(cmd) = cmd {
            self.run(cmd, None, window, cx);
            return true;
        }
        // 導覽鍵。
        let nav = match key {
            "up" => Some(Nav::Up),
            "down" => Some(Nav::Down),
            "home" => Some(Nav::Home),
            "end" => Some(Nav::End),
            _ => None,
        };
        if let Some(nav) = nav {
            if ctrl || shift {
                self.map.nav_mark(nav, ctrl, shift);
            } else {
                self.map.nav(nav);
            }
            self.after_select(window, cx);
            return true;
        }
        match (key, ctrl, shift, alt) {
            ("left", _, false, false) => {
                self.nav_left(ctrl, window, cx);
                true
            }
            ("right", _, false, false) => {
                self.nav_right(ctrl, window, cx);
                true
            }
            // Shift+→：收合中就展開；已展開等同 →；沒有子節點不動。
            ("right", false, true, false) => {
                self.map.reset_digits();
                let tree = self.map.doc.tree();
                let has_kids = self.map.selection().is_some_and(|s| tree.has_children(s));
                if self.map.expand_selected() {
                    self.after_select(window, cx);
                } else if has_kids {
                    self.nav_right(false, window, cx);
                }
                true
            }
            // Shift+←：展開中就收合；否則等同 ←。
            ("left", false, true, false) => {
                self.map.reset_digits();
                if self.map.collapse_selected() {
                    self.after_select(window, cx);
                } else {
                    self.nav_left(false, window, cx);
                }
                true
            }
            ("*", false, _, false) | ("8", false, true, false) => {
                self.map.reset_digits();
                self.run(Cmd::ExpandAll, None, window, cx);
                true
            }
            // GPUI 不區分數字鍵盤與主鍵盤的 `/`，兩者都收合（§8.2 的偏差，見報告）。
            ("/", false, false, false) => {
                self.map.reset_digits();
                self.run(Cmd::CollapseAll, None, window, cx);
                true
            }
            (d, false, false, false) if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                let c = d.chars().next().unwrap_or('0');
                if self.map.digit(c) {
                    self.after_select(window, cx);
                }
                self.map.show_index
            }
            _ => false,
        }
    }

    /// ←：退回父層。`ctrl`：保留多選，只移動選取。
    fn nav_left(&mut self, ctrl: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.map.nav_left(ctrl);
        self.after_select(window, cx);
    }

    /// →：收合中先展開，再沿路徑記憶前進到子節點。`ctrl`：保留多選，只移動選取。
    fn nav_right(&mut self, ctrl: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.map.nav_right(ctrl) {
            self.relayout(window);
            if let Some(s) = self.map.selection() {
                self.map.forward_from(s, ctrl);
            }
        }
        self.after_select(window, cx);
    }

    fn on_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 視窗蓋著時不能動到後面的心智圖。
        if self.overlay.is_some() {
            return;
        }
        // 結果清單沒有別的地方可以停：回到尋找視窗，沒開就回到畫布。
        if self.search_list_has_focus(window) {
            if !self.focus_find_window(cx) {
                window.focus(&self.focus, cx);
            }
            return;
        }
        if self.edit.is_some() {
            // 編輯框失去焦點的行為：非互動模式套用。
            self.commit_edit(false, window, cx);
            return;
        }
        self.run(Cmd::InsertChild, None, window, cx);
    }

    // ---- 關閉 ----

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.doc_dirty() {
            self.leave_doc(window, cx, |this, window, cx| this.close_window(window, cx));
            return false;
        }
        self.commit_edit(false, window, cx);
        if !self.map.doc.dirty {
            return true;
        }
        self.confirm_unsaved(window, cx, |this, _window, cx| {
            this.map.doc.dirty = false;
            cx.quit();
        });
        false
    }

    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_close(window, cx) {
            cx.quit();
        }
    }
}

/// 應用程式功能表的快捷鍵（§8.2 第 1 項）；編輯中也生效。
/// 文字框配色：只指定選取色（主題的 accent 在淺色主題裡近乎白色，看不出反白），其餘沿用主題。
pub(super) fn editor_style() -> InputEditorStyle {
    InputEditorStyle {
        selection: paint::color_a(paint::ACCENT, 0.35),
        ..InputEditorStyle::default()
    }
}

/// 輸入法組字時，把正在選字的那段反白（畫在文字框之後，用的是文字框這一幀的排版）。
fn ime_target_highlight(input: Entity<TextareaState>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let rects = input.update(cx, |state, cx| {
                let marked = state.marked_text_range(window, cx);
                let snap = marked.as_ref().and_then(|_| ime::snapshot());
                let target = snap.as_ref().and_then(|s| s.target());
                let (Some(marked), Some(target)) = (marked.clone(), target) else {
                    ime::log(snap.as_ref(), marked.as_ref(), 0);
                    return (marked.is_some(), Vec::new());
                };
                let (start, end) = (
                    marked.start + target.start,
                    (marked.start + target.end).min(marked.end),
                );
                let mut rects: Vec<Bounds<Pixels>> = Vec::new();
                for i in start..end {
                    let Some(b) = state.bounds_for_range(i..i + 1, bounds, window, cx) else {
                        continue;
                    };
                    match rects.last_mut() {
                        Some(last)
                            if last.origin.y == b.origin.y && b.origin.x >= last.origin.x =>
                        {
                            *last = Bounds::from_corners(
                                last.origin,
                                point(b.right().max(last.right()), last.bottom()),
                            );
                        }
                        _ => rects.push(b),
                    }
                }
                ime::log(snap.as_ref(), Some(&marked), rects.len());
                (true, rects)
            });
            let (composing, rects) = rects;
            // 輸入法在組字中移動選字位置時不一定會通知文字框，組字期間每一幀都重查一次。
            if composing {
                window.request_animation_frame();
            }
            for r in rects {
                window.paint_quad(fill(r, paint::color_a(paint::ACCENT, 0.35)));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn app_shortcut(key: &str, m: Modifiers) -> Option<Cmd> {
    let (c, s, a) = (m.control, m.shift, m.alt);
    Some(match (key, c, s, a) {
        ("n", true, false, false) => Cmd::New,
        ("f", true, false, false) => Cmd::Find,
        ("h", true, false, false) => Cmd::Replace,
        ("o", true, false, false) => Cmd::Open,
        ("s", true, false, false) => Cmd::Save,
        ("s", true, true, false) => Cmd::SaveAs,
        ("i", false, true, true) => Cmd::ToggleIndex,
        ("n", false, true, true) => Cmd::ToggleChildCount,
        ("=" | "+", true, _, false) => Cmd::ZoomIn,
        ("-", true, false, false) => Cmd::ZoomOut,
        ("0", true, false, false) => Cmd::ZoomReset,
        ("0", true, false, true) => Cmd::ZoomFit,
        ("f4", false, false, true) => Cmd::Exit,
        _ => return None,
    })
}

impl Render for MapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_layout(window);
        let view = cx.entity();
        let layout_rc = self.map.layout.clone();
        let origin_offset = self.origin;
        let center = self.center_offset();

        // 拖曳中：圖不重排，被拖的子樹跟著游標，最近的落點畫在最上層。
        let drag = match &self.gesture {
            Gesture::Drag(d) => Some(paint::DragPaint {
                subtree: d.subtree.clone(),
                copy: d.copy,
                origin: point(
                    d.pos.x - px(d.grab.0 * layout_rc.scale),
                    d.pos.y - px(d.grab.1 * layout_rc.scale),
                ),
                drop: d.drop,
                active: d.active,
            }),
            _ => None,
        };
        let marquee = match &self.gesture {
            Gesture::Marquee { start, current, .. } => Some(Rect::new(
                start.0.min(current.0),
                start.1.min(current.1),
                (start.0 - current.0).abs(),
                (start.1 - current.1).abs(),
            )),
            _ => None,
        };
        // 滑鼠離開視窗時 GPUI 會重畫，這裡就不再畫圓標。
        let adds: Vec<(AddMark, bool)> = self
            .add_hint
            .filter(|_| window.is_window_hovered() && self.edit.is_none())
            .and_then(|h| Some((h, self.map.add_marks(h.node)?)))
            .map(|(h, marks)| marks.map(|m| (m, h.hot == Some(m.side))).to_vec())
            .unwrap_or_default();
        let marks: HashSet<NodeId> = self.map.mark_set().clone();
        let search = self.search_paint();
        let cursor = match &self.gesture {
            Gesture::Drag(d) if !d.active => CursorStyle::OperationNotAllowed,
            Gesture::Drag(_) => CursorStyle::PointingHand,
            Gesture::Pan { .. } => CursorStyle::ResizeUpRightDownLeft,
            Gesture::ResizeList { .. } => CursorStyle::ResizeUpDown,
            _ if self.hover_node || adds.iter().any(|a| a.1) => CursorStyle::PointingHand,
            _ => CursorStyle::Arrow,
        };

        let canvas_el = canvas(
            move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                window.paint_quad(fill(bounds, white()));
                let o = point(
                    bounds.origin.x + px(origin_offset.0),
                    bounds.origin.y + px(origin_offset.1 + center),
                );
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let input = paint::PaintInput {
                        layout: &layout_rc,
                        origin: o,
                        marks: &marks,
                        marquee,
                        drag: drag.as_ref(),
                        search: search.as_ref(),
                        adds: &adds,
                    };
                    paint::paint(&input, window, cx);
                });
                window.set_cursor_style(cursor, &hitbox);

                let v = view.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.mouse_down(e, window, cx));
                    }
                });
                let v = view.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let over = hb.is_hovered(window) && window.is_window_active();
                        v.update(cx, |this, cx| this.mouse_move(e, over, cx));
                    }
                });
                let v = view.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.mouse_up(e, window, cx));
                    }
                });
                view.update(cx, |this, cx| {
                    if this.viewport != bounds {
                        this.viewport = bounds;
                        cx.notify();
                    }
                });
                let v = view.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.scroll_wheel(e, window, cx));
                    }
                });
            },
        )
        .size_full();

        let mut canvas_area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(canvas_el);
        // 小地圖在編輯框之下：編輯框變長時不會被小地圖蓋住。
        if let Some(m) = self.render_minimap(cx) {
            canvas_area = canvas_area.child(m);
        }
        if let Some(session) = &self.edit
            && let Some(b) = self.edit_box(&session.kind)
        {
            // 編輯框疊在方塊上：同樣的外框與圓角，文字從方塊文字的位置開始；文字變長時才往右、往下長。
            let (rect, scale) = (b.rect, self.map.layout.scale);
            let text = session.input.read(cx).value().to_string();
            let measure = |s: &str| Self::text_width(window, s);
            let lines = wrap(&text, layout::MAX_NAME_WIDTH, &measure);
            let widest = lines.iter().map(|l| measure(l)).fold(0.0, f32::max) * scale;
            let inset_x = b.name_x - rect.x;
            let inset_y = layout::PADDING_Y * scale;
            // 文字框右邊固定保留 TEXTAREA_RIGHT_MARGIN 給游標，再多留一點餘裕，免得最後一個字被折到下一行。
            let slack = EDIT_WIDTH_SLACK + widest * 0.01;
            let w = rect
                .w
                .max(inset_x + widest + TEXTAREA_RIGHT_MARGIN + 1.0 + slack);
            let h = rect
                .h
                .max(lines.len().max(1) as f32 * self.line_height * scale + 2.0 * inset_y);
            let radius = if b.rounded { 6.0 * scale } else { 0.0 };
            canvas_area = canvas_area.child(
                div()
                    .key_context(EDIT_CONTEXT)
                    .absolute()
                    .left(px(self.origin.0 + rect.x))
                    .top(px(self.origin.1 + center + rect.y))
                    .w(px(w))
                    .h(px(h))
                    .pl(px(inset_x - 1.0))
                    .pt(px(inset_y - 1.0))
                    .rounded(px(radius))
                    .bg(white())
                    .border_1()
                    .border_color(paint::color(paint::ACCENT))
                    .font_family(FONT_FAMILY)
                    .text_size(px(FONT_PX * scale))
                    .line_height(px(self.line_height * scale))
                    .text_color(black())
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .child(Textarea::new(&session.input))
                            .child(ime_target_highlight(session.input.clone())),
                    ),
            );
        }

        let status = div()
            .h(px(STATUS_BAR_H))
            .flex()
            .flex_row()
            .items_center()
            .border_t_1()
            .border_color(rgb(0xd0d0d0))
            .bg(rgb(0xf3f3f3))
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .px(px(8.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(self.status_text()),
            )
            // 視窗開著時提示顯示在視窗裡。
            .children(
                self.render_notice()
                    .filter(|_| self.overlay.is_none())
                    .map(|n| div().px(px(8.)).child(n)),
            )
            .child(div().h_full().w(px(1.)).bg(rgb(0xd0d0d0)))
            .child(
                div()
                    .w(px(64.))
                    .px(px(8.))
                    .child(format!("{}%", (self.map.layout.scale * 100.0).round())),
            );

        let mut root = div()
            .id("mindmap")
            .size_full()
            .flex()
            .flex_col()
            .bg(white())
            .text_color(black())
            .font_family("Microsoft JhengHei UI")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TabKey, window, cx| this.on_tab(window, cx)))
            .on_action(
                cx.listener(|this, _: &ShiftTabKey, window, cx| this.on_tab(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CommitEdit, window, cx| {
                this.commit_edit(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CancelEdit, window, cx| this.cancel_edit(window, cx)))
            .capture_key_down(cx.listener(Self::on_key))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let target = paths
                    .paths()
                    .iter()
                    .find(|p| files::is_openable(p))
                    .cloned();
                if let Some(path) = target {
                    cx.defer_in(window, move |this, window, cx| {
                        window.activate_window();
                        this.leave_doc(window, cx, move |this, window, cx| {
                            this.commit_edit(false, window, cx);
                            this.confirm_unsaved(window, cx, move |this, window, cx| {
                                this.load_path(&path, window, cx)
                            });
                        });
                    });
                }
                let _ = this;
            }))
            .child(menu::menu_bar(self, cx))
            .child(canvas_area)
            .children(self.render_search_list(window, cx))
            .child(status);
        if let Some(o) = self.render_overlay(cx) {
            root = root.child(o);
        }
        if let Some(m) = &self.menu {
            root = root.child(menu::render_open(m, self, cx));
        }
        root
    }
}
