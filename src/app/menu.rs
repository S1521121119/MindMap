//! 功能表列與右鍵選單（§8.7、§10.3）：自繪的彈出清單。
//!
//! 標籤裡的 `&` 標出便捷鍵字母（例如 `開新檔案(&N)`）：畫面上不顯示 `&`，
//! 按住或單按 `Alt`、或用鍵盤開啟選單時，便捷鍵字母加底線（同 WinForms）。

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::MapView;
use crate::interaction::{PasteMode, Reorder};
use crate::tree::{NodeId, TaskState};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    New,
    Open,
    Save,
    SaveAs,
    /// 開啟「最近開啟的檔案」第幾筆（從 0 起算）。
    OpenRecent(usize),
    ClearRecent,
    Exit,
    Import(Import),
    ExportOutline,
    ExportCsv,
    ExportText,
    ExportImage,
    ExportHtml,
    ExportMarkdown,
    /// 匯出選取項目的樹狀圖，沒有選取時是整張圖（F3）。
    ExportTreeText,
    /// 只匯出選取的項目（右鍵選單）。
    ExportSelection(Export),
    SaveImage,
    Undo,
    Redo,
    Cut,
    Copy,
    CopyPath,
    Paste(PasteMode),
    Reorder(Reorder),
    Delete,
    SelectAll,
    /// 開啟尋找視窗，`Replace` 是取代。
    Find,
    Replace,
    InsertAfter,
    InsertBefore,
    InsertChild,
    Rename,
    PreviewDoc,
    EditDoc,
    OpenExternal,
    DeleteDoc,
    Group,
    /// 切換待辦狀態（Ctrl+T）。
    ToggleTask,
    /// 切換節點樣式：一般節點 ↔ TaskNode（Ctrl+Shift+T）。
    ToggleKind,
    /// 展開或摺疊對象自己這一層（F）。
    ToggleFold,
    ExpandAll,
    CollapseAll,
    ToggleIndex,
    ToggleChildCount,
    /// 檢視 > 待辦 > Show All：三種狀態都顯示。
    ShowAllTasks,
    /// 檢視 > 待辦 > Clear All：三種狀態都不顯示。
    HideAllTasks,
    /// 檢視 > 待辦：切換某個狀態的 TaskNode 要不要顯示。
    ToggleTaskFilter(TaskState),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ZoomFit,
    ToggleMark,
}

impl Cmd {
    /// 從選單執行後選單不關（檢視 > 待辦）：可以連續改幾項，按 Esc 或點別處才關。
    pub fn keeps_menu_open(self) -> bool {
        matches!(
            self,
            Cmd::ShowAllTasks | Cmd::HideAllTasks | Cmd::ToggleTaskFilter(_)
        )
    }
}

/// 匯入格式。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Import {
    Outline,
    Csv,
}

/// 匯出格式。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Export {
    Outline,
    Text,
    Csv,
    Image,
    Html,
    Markdown,
}

pub enum Entry {
    Item {
        label: String,
        shortcut: &'static str,
        enabled: bool,
        checked: Option<bool>,
        cmd: Cmd,
    },
    /// 子選單：滑鼠移過、`→`、`Enter` 或便捷鍵展開。
    Sub {
        label: String,
        entries: Vec<Entry>,
    },
    Sep,
}

impl Entry {
    fn enabled(&self) -> bool {
        match self {
            Entry::Item { enabled, .. } => *enabled,
            Entry::Sub { .. } => true,
            Entry::Sep => false,
        }
    }

    fn mnemonic(&self) -> Option<char> {
        match self {
            Entry::Item { label, .. } | Entry::Sub { label, .. } => {
                parse_label(label).1.map(|(_, c)| c)
            }
            Entry::Sep => None,
        }
    }
}

fn item(label: &str, shortcut: &'static str, enabled: bool, cmd: Cmd) -> Entry {
    Entry::Item {
        label: label.to_string(),
        shortcut,
        enabled,
        checked: None,
        cmd,
    }
}

fn check(label: &str, shortcut: &'static str, on: bool, cmd: Cmd) -> Entry {
    Entry::Item {
        label: label.to_string(),
        shortcut,
        enabled: true,
        checked: Some(on),
        cmd,
    }
}

fn sub(label: &str, entries: Vec<Entry>) -> Entry {
    Entry::Sub {
        label: label.to_string(),
        entries,
    }
}

/// 拆出顯示文字與便捷鍵：`"開新檔案(&N)"` → `("開新檔案(N)", Some((位元組位置, 'n')))`。
pub fn parse_label(label: &str) -> (String, Option<(usize, char)>) {
    let mut text = String::with_capacity(label.len());
    let mut mnemonic = None;
    let mut chars = label.chars();
    while let Some(c) = chars.next() {
        if c == '&'
            && let Some(next) = chars.next()
        {
            if next != '&' && mnemonic.is_none() {
                mnemonic = Some((text.len(), next.to_ascii_lowercase()));
            }
            text.push(next);
            continue;
        }
        text.push(c);
    }
    (text, mnemonic)
}

/// 標籤文字；`cues` 為 true 時便捷鍵字母加底線。
fn label_text(label: &str, cues: bool) -> StyledText {
    let (text, mnemonic) = parse_label(label);
    let underline = mnemonic.filter(|_| cues).map(|(at, c)| {
        let style = HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            }),
            ..Default::default()
        };
        (at..at + c.len_utf8(), style)
    });
    StyledText::new(text).with_highlights(underline)
}

/// `Alt` 鍵的狀態：按住時顯示底線；單按放開後「待命」，等下一個字母開選單。
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum AltState {
    #[default]
    Idle,
    /// 按住 `Alt`；`other_key` 為按住期間按過別的鍵（不是單按）。
    Held { other_key: bool },
    /// 單按 `Alt` 放開：反白功能表列第幾個標題。
    Armed(usize),
}

impl AltState {
    pub fn cues(self) -> bool {
        self != AltState::Idle
    }
}

/// 展開中的子選單。
struct OpenSub {
    parent: usize,
    highlight: Option<usize>,
}

pub struct OpenMenu {
    pos: Point<Pixels>,
    entries: Vec<Entry>,
    pub target: Option<NodeId>,
    pub bar_index: Option<usize>,
    /// 反白的項目（滑鼠移過或方向鍵）。
    highlight: Option<usize>,
    sub: Option<OpenSub>,
    /// 用鍵盤開的選單一律顯示便捷鍵底線。
    pub keyboard: bool,
}

/// 「最近開啟的檔案」子選單：清空、分隔線、`01:`～`10:` 各筆路徑（沒有記錄的不顯示）。
fn recent_menu() -> Entry {
    let list = super::recent::load();
    let mut entries = vec![item(
        "清空最近使用的檔案(&C)",
        "",
        !list.is_empty(),
        Cmd::ClearRecent,
    )];
    if !list.is_empty() {
        entries.push(Entry::Sep);
    }
    entries.extend(list.iter().enumerate().map(|(i, p)| {
        // 便捷鍵是編號的最後一位數（01～09 → 1～9，10 → 0）；路徑裡的 `&` 要寫成 `&&`。
        let n = format!("{:02}", i + 1);
        let path = p.display().to_string().replace('&', "&&");
        let label = format!("{}&{}: {path}", &n[..1], &n[1..]);
        item(&label, "", true, Cmd::OpenRecent(i))
    }));
    sub("最近開啟的檔案(&R)", entries)
}

/// 檢視 > 待辦：Show All／Clear All 是指令（本身不打勾），三個 Show 預設打勾、可以全部取消。
fn task_menu(f: crate::layout::TaskFilter) -> Entry {
    sub(
        "待辦(&D)",
        vec![
            item("Show &All", "", true, Cmd::ShowAllTasks),
            item("&Clear All", "", true, Cmd::HideAllTasks),
            Entry::Sep,
            check(
                "Show &To Do",
                "",
                f.todo,
                Cmd::ToggleTaskFilter(TaskState::ToDo),
            ),
            check(
                "Show On &Going",
                "",
                f.ongoing,
                Cmd::ToggleTaskFilter(TaskState::OnGoing),
            ),
            check(
                "Show &Done",
                "",
                f.done,
                Cmd::ToggleTaskFilter(TaskState::Done),
            ),
        ],
    )
}

/// 功能表列標題；`&` 後的字母是 `Alt` 快速鍵。
const BAR_TITLES: [&str; 4] = ["檔案(&F)", "編輯(&E)", "檢視(&V)", "工具(&T)"];
pub const BAR_COUNT: usize = BAR_TITLES.len();
const BAR_TITLE_W: f32 = 64.0;

/// 字母對應的功能表（`Alt+字母`，或單按 `Alt` 後的字母）。
pub fn bar_for_mnemonic(key: &str) -> Option<usize> {
    let mut chars = key.chars();
    let c = chars
        .next()
        .filter(|_| chars.next().is_none())?
        .to_ascii_lowercase();
    BAR_TITLES
        .iter()
        .position(|t| parse_label(t).1.is_some_and(|(_, m)| m == c))
}

/// `Alt+字母` 對應的功能表。
pub fn bar_for_key(key: &str, m: &Modifiers) -> Option<usize> {
    (m.alt && !m.control && !m.shift && !m.platform)
        .then(|| bar_for_mnemonic(key))
        .flatten()
}

/// 從 `cur` 往 `step` 方向找下一個可用項目，頭尾相接。
fn next_enabled(entries: &[Entry], cur: Option<usize>, step: isize) -> Option<usize> {
    let n = entries.len() as isize;
    let mut i = cur.map_or(if step > 0 { -1 } else { n }, |h| h as isize);
    for _ in 0..n {
        i = (i + step).rem_euclid(n);
        if entries[i as usize].enabled() {
            return Some(i as usize);
        }
    }
    cur
}

impl OpenMenu {
    /// 開功能表列第 `index` 個選單；`keyboard` 為 true 時反白第一個可用項目。
    pub fn bar(view: &MapView, index: usize, keyboard: bool, cx: &App) -> Self {
        let pos = point(px(BAR_TITLE_W * index as f32), px(super::MENU_BAR_H));
        let map = &view.map;
        let has_target = map.selection().is_some() || !map.marks().is_empty();
        let entries = match index {
            0 => vec![
                item("開新檔案(&N)", "Ctrl+N", true, Cmd::New),
                item("開啟舊檔(&O)...", "Ctrl+O", true, Cmd::Open),
                item("儲存(&S)", "Ctrl+S", true, Cmd::Save),
                item("另存新檔(&A)...", "Ctrl+Shift+S", true, Cmd::SaveAs),
                Entry::Sep,
                recent_menu(),
                Entry::Sep,
                item("結束(&X)", "Alt+F4", true, Cmd::Exit),
            ],
            1 => vec![
                item("復原(&U)", "Ctrl+Z", map.doc.can_undo(), Cmd::Undo),
                item("重做(&R)", "Ctrl+Y", map.doc.can_redo(), Cmd::Redo),
                Entry::Sep,
                item("剪下(&T)", "Ctrl+X", has_target, Cmd::Cut),
                item("複製(&C)", "Ctrl+C", has_target, Cmd::Copy),
                item(
                    "貼上(&P)",
                    "Ctrl+V",
                    view.has_clipboard_nodes(cx),
                    Cmd::Paste(PasteMode::After),
                ),
                item("刪除(&D)", "Del", has_target, Cmd::Delete),
                item("全選(&A)", "Ctrl+A", true, Cmd::SelectAll),
                item("尋找(&F)...", "Ctrl+F", true, Cmd::Find),
                item("取代(&H)...", "Ctrl+H", true, Cmd::Replace),
                Entry::Sep,
                item(
                    "插入(&I)",
                    "Enter",
                    map.selection().is_some(),
                    Cmd::InsertAfter,
                ),
            ],
            2 => vec![
                check(
                    "顯示編號(&S)",
                    "Shift+Alt+I",
                    map.show_index,
                    Cmd::ToggleIndex,
                ),
                check(
                    "顯示子節點數(&C)",
                    "Shift+Alt+N",
                    map.show_child_count,
                    Cmd::ToggleChildCount,
                ),
                Entry::Sep,
                task_menu(map.task_filter),
                Entry::Sep,
                item("放大(&I)", "Ctrl++", map.zoom_percent < 500.0, Cmd::ZoomIn),
                item("縮小(&O)", "Ctrl+-", map.zoom_percent > 20.0, Cmd::ZoomOut),
                item("重設縮放(&R)", "Ctrl+0", true, Cmd::ZoomReset),
                item("符合視窗(&F)", "Ctrl+Alt+0", true, Cmd::ZoomFit),
            ],
            _ => vec![
                sub(
                    "匯入(&I)",
                    vec![
                        item("大綱(&O) (.txt)...", "", true, Cmd::Import(Import::Outline)),
                        item("表格(&C) (.csv)...", "", true, Cmd::Import(Import::Csv)),
                    ],
                ),
                sub(
                    "匯出(&E)",
                    vec![
                        item("大綱(&O) (.txt)...", "", true, Cmd::ExportOutline),
                        item("樹狀圖(&T) (.txt)...", "", true, Cmd::ExportText),
                        item("表格(&C) (.csv)...", "", true, Cmd::ExportCsv),
                        item("Markdown(&M) (.md)...", "", true, Cmd::ExportMarkdown),
                        item("圖片(&I) (.png)...", "", true, Cmd::ExportImage),
                        item("網頁(&H) (.html)...", "", true, Cmd::ExportHtml),
                    ],
                ),
            ],
        };
        let mut menu = OpenMenu {
            pos,
            entries,
            target: None,
            bar_index: Some(index),
            highlight: None,
            sub: None,
            keyboard,
        };
        if keyboard {
            menu.move_highlight(1);
        }
        menu
    }

    /// 依目前狀態重建項目（打勾會變），反白與展開的子選單不變。
    pub fn refreshed(self, view: &MapView, cx: &App) -> Self {
        let Some(index) = self.bar_index else {
            return self;
        };
        OpenMenu {
            highlight: self.highlight,
            sub: self.sub,
            keyboard: self.keyboard,
            ..OpenMenu::bar(view, index, false, cx)
        }
    }

    fn sub_entries(&self) -> Option<&[Entry]> {
        match self.entries.get(self.sub.as_ref()?.parent)? {
            Entry::Sub { entries, .. } => Some(entries),
            _ => None,
        }
    }

    /// 展開第 `i` 項的子選單；`keyboard` 為 true 時反白子選單第一個可用項目。
    fn open_sub(&mut self, i: usize, keyboard: bool) {
        self.highlight = Some(i);
        self.sub = Some(OpenSub {
            parent: i,
            highlight: None,
        });
        if keyboard {
            let first = self.sub_entries().and_then(|e| next_enabled(e, None, 1));
            if let Some(s) = self.sub.as_mut() {
                s.highlight = first;
            }
        }
    }

    /// 反白往下（`step` = 1）或往上（-1）移到下一個可用項目，頭尾相接；子選單展開時移動子選單的反白。
    pub fn move_highlight(&mut self, step: isize) {
        if let Some(entries) = self.sub_entries() {
            let next = next_enabled(entries, self.sub.as_ref().and_then(|s| s.highlight), step);
            if let Some(s) = self.sub.as_mut() {
                s.highlight = next;
            }
        } else {
            self.highlight = next_enabled(&self.entries, self.highlight, step);
        }
    }

    /// `→`：反白的是子選單就展開，回傳 true；否則交給呼叫端切換功能表。
    pub fn right(&mut self) -> bool {
        if self.sub.is_some() {
            return false;
        }
        match self.highlight {
            Some(i) if matches!(self.entries[i], Entry::Sub { .. }) => {
                self.open_sub(i, true);
                true
            }
            _ => false,
        }
    }

    /// `←`：子選單展開時收起，回傳 true。
    pub fn left(&mut self) -> bool {
        self.sub.take().is_some()
    }

    /// `Esc`：先收子選單，回傳 false 表示要關掉整個選單。
    pub fn escape(&mut self) -> bool {
        self.left()
    }

    /// `Enter`：反白的是子選單就展開，是一般項目就回傳指令。
    pub fn activate(&mut self) -> Option<Cmd> {
        if let Some(s) = &self.sub {
            return match self.sub_entries()?.get(s.highlight?)? {
                Entry::Item {
                    enabled: true, cmd, ..
                } => Some(*cmd),
                _ => None,
            };
        }
        let i = self.highlight?;
        match &self.entries[i] {
            Entry::Item {
                enabled: true, cmd, ..
            } => Some(*cmd),
            Entry::Sub { .. } => {
                self.open_sub(i, true);
                None
            }
            _ => None,
        }
    }

    /// 便捷鍵字母：符合的子選單就展開，符合的項目就回傳指令；`None` 表示沒有符合的項目。
    pub fn mnemonic(&mut self, key: &str) -> Option<Option<Cmd>> {
        let mut chars = key.chars();
        let c = chars
            .next()
            .filter(|_| chars.next().is_none())?
            .to_ascii_lowercase();
        let level: &[Entry] = self.sub_entries().unwrap_or(&self.entries);
        let i = level
            .iter()
            .position(|e| e.enabled() && e.mnemonic() == Some(c))?;
        if let Some(s) = self.sub.as_mut() {
            s.highlight = Some(i);
        } else {
            self.highlight = Some(i);
        }
        Some(self.activate())
    }

    /// 右鍵選單；`target` 是點到的節點，點在空白處時是選取節點。
    pub fn context(
        view: &MapView,
        target: Option<NodeId>,
        on_empty: bool,
        pos: Point<Pixels>,
        cx: &App,
    ) -> Self {
        let map = &view.map;
        let tree = map.doc.tree();
        let mut entries = Vec::new();
        // 有文件的節點才有，放在最前面。
        if target.is_some_and(|t| view.has_doc(t)) {
            entries.extend([item("預覽", "Space", true, Cmd::PreviewDoc), Entry::Sep]);
        }
        entries.extend([
            item("復原", "Ctrl+Z", map.doc.can_undo(), Cmd::Undo),
            item("重做", "Ctrl+Y", map.doc.can_redo(), Cmd::Redo),
        ]);
        // 只在右鍵按在空白處時出現；放在前面，選單很長時也看得到。
        if on_empty {
            entries.extend([Entry::Sep, item("另存圖片...", "", true, Cmd::SaveImage)]);
        }
        if let Some(t) = target.filter(|&t| tree.contains(t)) {
            let drawn = map.is_drawn(t);
            let objects = view.objects(Some(t));
            let any_kids = objects.iter().any(|&n| tree.has_children(n));
            let can_fold = view
                .marked_objects(Some(t))
                .iter()
                .any(|&n| tree.has_children(n));
            let has_doc = view.has_doc(t);
            let clip = view.has_clipboard_nodes(cx) || map.cut.is_some();
            let parent = tree.parent(t).unwrap_or(crate::tree::ROOT);
            let sib_ok = clip && !map.in_cut_subtree(parent);
            let child_ok = clip && !map.in_cut_subtree(t);
            let task_ok = map.doc.can_toggle_task(&view.marked_objects(Some(t)));
            entries.extend([
                Entry::Sep,
                item("插入之前", "Ctrl+Shift+I", drawn, Cmd::InsertBefore),
                item("插入之後", "Ctrl+I", drawn, Cmd::InsertAfter),
                item("插入子項", "Tab", drawn, Cmd::InsertChild),
                item("重新命名", "F2", drawn, Cmd::Rename),
                item(
                    if has_doc {
                        "編輯文件"
                    } else {
                        "建立文件"
                    },
                    "Ctrl+Enter",
                    true,
                    Cmd::EditDoc,
                ),
            ]);
            if has_doc {
                entries.push(item("外部開啟", "", true, Cmd::OpenExternal));
            }
            entries.extend([
                item("刪除文件", "Ctrl+Del", has_doc, Cmd::DeleteDoc),
                item("群組", "Ctrl+G", drawn, Cmd::Group),
                Entry::Sep,
                item("切換待辦狀態", "Ctrl+T", task_ok, Cmd::ToggleTask),
                item("切換節點樣式", "Ctrl+Shift+T", true, Cmd::ToggleKind),
                Entry::Sep,
                item("複製", "Ctrl+C", true, Cmd::Copy),
                item("複製(路徑)", "Ctrl+Shift+C", true, Cmd::CopyPath),
                item("剪下", "Ctrl+X", true, Cmd::Cut),
                item(
                    "貼上之前",
                    "Ctrl+Shift+V",
                    sib_ok,
                    Cmd::Paste(PasteMode::Before),
                ),
                item("貼上之後", "Ctrl+V", sib_ok, Cmd::Paste(PasteMode::After)),
                item(
                    "貼上作為子節點",
                    "Ctrl+Alt+V",
                    child_ok,
                    Cmd::Paste(PasteMode::Child),
                ),
                item(
                    "貼上作為第一個子節點",
                    "Ctrl+Alt+Shift+V",
                    child_ok,
                    Cmd::Paste(PasteMode::ChildFirst),
                ),
                sub(
                    "匯出選取項目",
                    vec![
                        item(
                            "大綱 (.txt)...",
                            "",
                            true,
                            Cmd::ExportSelection(Export::Outline),
                        ),
                        item(
                            "樹狀圖 (.txt)...",
                            "F3",
                            true,
                            Cmd::ExportSelection(Export::Text),
                        ),
                        item(
                            "表格 (.csv)...",
                            "",
                            true,
                            Cmd::ExportSelection(Export::Csv),
                        ),
                        item(
                            "Markdown (.md)...",
                            "",
                            true,
                            Cmd::ExportSelection(Export::Markdown),
                        ),
                        item(
                            "圖片 (.png)...",
                            "",
                            true,
                            Cmd::ExportSelection(Export::Image),
                        ),
                        item(
                            "網頁 (.html)...",
                            "",
                            true,
                            Cmd::ExportSelection(Export::Html),
                        ),
                    ],
                ),
                Entry::Sep,
                item("刪除", "Del", true, Cmd::Delete),
                Entry::Sep,
                item("展開/摺疊", "F", can_fold, Cmd::ToggleFold),
                item("全部展開", "*", any_kids, Cmd::ExpandAll),
                item("全部摺疊", "/", any_kids, Cmd::CollapseAll),
            ]);
        }
        entries.extend([
            Entry::Sep,
            check("顯示編號", "Shift+Alt+I", map.show_index, Cmd::ToggleIndex),
            check(
                "顯示子節點數",
                "Shift+Alt+N",
                map.show_child_count,
                Cmd::ToggleChildCount,
            ),
            item("符合視窗", "Ctrl+Alt+0", true, Cmd::ZoomFit),
            item("重設縮放", "Ctrl+0", true, Cmd::ZoomReset),
            item("放大", "Ctrl++", map.zoom_percent < 500.0, Cmd::ZoomIn),
            item("縮小", "Ctrl+-", map.zoom_percent > 20.0, Cmd::ZoomOut),
        ]);
        OpenMenu {
            pos,
            entries,
            target,
            bar_index: None,
            highlight: None,
            sub: None,
            keyboard: false,
        }
    }
}

pub fn menu_bar(view: &MapView, cx: &mut Context<MapView>) -> impl IntoElement {
    let open = view.menu.as_ref().and_then(|m| m.bar_index);
    let armed = match view.alt {
        AltState::Armed(i) => Some(i),
        _ => None,
    };
    let cues = view.show_menu_cues();
    div()
        .h(px(super::MENU_BAR_H))
        .flex()
        .flex_row()
        .items_center()
        .bg(rgb(0xf5f5f5))
        .border_b_1()
        .border_color(rgb(0xd8d8d8))
        .text_size(px(13.))
        // 點標題以外的地方：關掉選單。
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.menu.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .children(BAR_TITLES.iter().enumerate().map(|(i, title)| {
            div()
                .id(("menu-title", i))
                .h_full()
                .w(px(BAR_TITLE_W))
                .flex()
                .items_center()
                .justify_center()
                .when(open == Some(i), |d| d.bg(rgb(0xcce4f7)))
                .when(open.is_none() && armed == Some(i), |d| d.bg(rgb(0xe5f1fb)))
                .hover(|s| s.bg(rgb(0xe5f1fb)))
                .child(label_text(title, cues))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        this.commit_edit(false, window, cx);
                        this.alt = AltState::Idle;
                        this.menu = if this.menu.as_ref().and_then(|m| m.bar_index) == Some(i) {
                            None
                        } else {
                            Some(OpenMenu::bar(this, i, false, cx))
                        };
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                    if let Some(m) = this.menu.as_ref()
                        && let Some(open) = m.bar_index
                        && open != i
                    {
                        let keyboard = m.keyboard;
                        this.menu = Some(OpenMenu::bar(this, i, false, cx));
                        if let Some(m) = this.menu.as_mut() {
                            m.keyboard = keyboard;
                        }
                        cx.notify();
                    }
                }))
        }))
}

/// 一層選單的列；`parent` 是子選單所屬的上層項目（最上層為 None）。
fn render_rows(
    m: &OpenMenu,
    entries: &[Entry],
    parent: Option<usize>,
    cues: bool,
    cx: &mut Context<MapView>,
) -> Vec<AnyElement> {
    let target = m.target;
    let highlight = match parent {
        Some(_) => m.sub.as_ref().and_then(|s| s.highlight),
        None => m.highlight,
    };
    let open_sub = m.sub.as_ref().map(|s| s.parent);
    let id_base = if parent.is_some() {
        "submenu-item"
    } else {
        "menu-item"
    };
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let (label, shortcut, enabled, checked, cmd, is_sub) = match e {
                Entry::Sep => {
                    return div()
                        .my(px(3.))
                        .h(px(1.))
                        .bg(rgb(0xdddddd))
                        .into_any_element();
                }
                Entry::Item {
                    label,
                    shortcut,
                    enabled,
                    checked,
                    cmd,
                } => (label, *shortcut, *enabled, *checked, Some(*cmd), false),
                Entry::Sub { label, .. } => (label, "▶", true, None, None, true),
            };
            let row = div()
                .id((id_base, i))
                .relative()
                .flex()
                .flex_row()
                .items_center()
                .h(px(24.))
                .px(px(6.))
                .gap(px(6.))
                .when(highlight == Some(i), |d| d.bg(rgb(0xcce4f7)))
                .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                    let Some(open) = this.menu.as_mut() else {
                        return;
                    };
                    let h = enabled.then_some(i);
                    match parent {
                        Some(p) => {
                            open.highlight = Some(p);
                            if let Some(s) = open.sub.as_mut().filter(|s| s.highlight != h) {
                                s.highlight = h;
                                cx.notify();
                            }
                        }
                        None => {
                            if open.highlight != h || (is_sub && open.sub.is_none()) {
                                open.highlight = h;
                                if is_sub {
                                    if open.sub.as_ref().is_none_or(|s| s.parent != i) {
                                        open.open_sub(i, false);
                                    }
                                } else {
                                    open.sub = None;
                                }
                                cx.notify();
                            }
                        }
                    }
                }))
                .text_color(if enabled {
                    black()
                } else {
                    rgb(0xa0a0a0).into()
                })
                .child(
                    div()
                        .w(px(14.))
                        .child(if checked == Some(true) { "✓" } else { "" }),
                )
                .child(
                    div()
                        .flex_1()
                        .whitespace_nowrap()
                        .child(label_text(label, cues)),
                )
                .child(div().pl(px(24.)).text_color(rgb(0x707070)).child(shortcut))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseUpEvent, window, cx| {
                        if is_sub {
                            if let Some(open) = this.menu.as_mut()
                                && open.sub.as_ref().is_none_or(|s| s.parent != i)
                            {
                                open.open_sub(i, false);
                                cx.notify();
                            }
                            return;
                        }
                        let Some(cmd) = cmd.filter(|_| enabled) else {
                            return;
                        };
                        this.run_from_menu(cmd, target, window, cx);
                    }),
                );
            match e {
                Entry::Sub {
                    entries: sub_entries,
                    ..
                } if parent.is_none() && open_sub == Some(i) => {
                    let rows = render_rows(m, sub_entries, Some(i), cues, cx);
                    row.child(
                        div()
                            .absolute()
                            .left_full()
                            .top(px(-4.))
                            // 最後才畫：子選單放不下而往左移、蓋到上層選單時，上層後面的列不會畫在它上面。
                            .child(deferred(
                                anchored()
                                    .snap_to_window()
                                    .child(menu_panel(rows).occlude()),
                            )),
                    )
                    .into_any_element()
                }
                _ => row.into_any_element(),
            }
        })
        .collect()
}

fn menu_panel(rows: Vec<AnyElement>) -> Div {
    div()
        .min_w(px(220.))
        .py(px(3.))
        .bg(white())
        .border_1()
        .border_color(rgb(0xa0a0a0))
        .shadow_md()
        .text_size(px(13.))
        .children(rows)
}

pub fn render_open(m: &OpenMenu, view: &MapView, cx: &mut Context<MapView>) -> impl IntoElement {
    let cues = view.show_menu_cues();
    let rows = render_rows(m, &m.entries, None, cues, cx);
    let mut pos = m.pos;
    pos.x = pos.x.max(px(0.));
    // 功能表列的選單開著時不蓋住功能表列：滑鼠移到別的標題要能直接換過去。
    let top = if m.bar_index.is_some() {
        super::MENU_BAR_H
    } else {
        0.0
    };
    div()
        .absolute()
        .top(px(top))
        .left_0()
        .right_0()
        .bottom_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }),
        )
        .child(
            anchored()
                .position(pos)
                .snap_to_window()
                .child(menu_panel(rows)),
        )
}

#[cfg(test)]
mod tests {
    use super::{bar_for_mnemonic, parse_label};

    #[test]
    fn parse_label_finds_mnemonic() {
        assert_eq!(
            parse_label("開新檔案(&N)"),
            ("開新檔案(N)".to_string(), Some(("開新檔案(".len(), 'n')))
        );
        assert_eq!(parse_label("複製(路徑)"), ("複製(路徑)".to_string(), None));
        assert_eq!(parse_label("A && B"), ("A & B".to_string(), None));
    }

    #[test]
    fn bar_mnemonics() {
        assert_eq!(bar_for_mnemonic("f"), Some(0));
        assert_eq!(bar_for_mnemonic("T"), Some(3));
        assert_eq!(bar_for_mnemonic("q"), None);
        assert_eq!(bar_for_mnemonic("f1"), None);
    }
}
