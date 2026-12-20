//! 功能表列與右鍵選單（§8.7、§10.3）：自繪的彈出清單。

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::MapView;
use crate::interaction::PasteMode;
use crate::tree::NodeId;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    New,
    Open,
    Save,
    SaveAs,
    Exit,
    Import,
    ExportCsv,
    ExportText,
    ExportImage,
    ExportHtml,
    SaveImage,
    Undo,
    Redo,
    Cut,
    Copy,
    CopyPath,
    Paste(PasteMode),
    Delete,
    SelectAll,
    InsertAfter,
    InsertBefore,
    InsertChild,
    Rename,
    OpenDoc,
    Group,
    ExpandAll,
    CollapseAll,
    ToggleIndex,
    ToggleChildCount,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ZoomFit,
    ToggleMark,
}

pub enum Entry {
    Item { label: String, shortcut: &'static str, enabled: bool, checked: Option<bool>, cmd: Cmd },
    Sep,
}

fn item(label: &str, shortcut: &'static str, enabled: bool, cmd: Cmd) -> Entry {
    Entry::Item { label: label.to_string(), shortcut, enabled, checked: None, cmd }
}

fn check(label: &str, shortcut: &'static str, on: bool, cmd: Cmd) -> Entry {
    Entry::Item { label: label.to_string(), shortcut, enabled: true, checked: Some(on), cmd }
}

pub struct OpenMenu {
    pos: Point<Pixels>,
    entries: Vec<Entry>,
    pub target: Option<NodeId>,
    pub bar_index: Option<usize>,
    /// 反白的項目（滑鼠移過或方向鍵）。
    highlight: Option<usize>,
}

/// 功能表列標題與 Alt 快速鍵。
const BAR_TITLES: [(&str, &str); 4] = [("檔案(F)", "f"), ("編輯(E)", "e"), ("檢視(V)", "v"), ("工具(T)", "t")];
const BAR_TITLE_W: f32 = 64.0;

/// `Alt+字母` 對應的功能表。
pub fn bar_for_key(key: &str, m: &Modifiers) -> Option<usize> {
    (m.alt && !m.control && !m.shift && !m.platform).then(|| BAR_TITLES.iter().position(|(_, k)| *k == key)).flatten()
}

impl OpenMenu {
    /// 開功能表列第 `index` 個選單；`keyboard` 為 true 時反白第一個可用項目。
    pub fn bar(view: &MapView, index: usize, keyboard: bool, cx: &App) -> Self {
        let pos = point(px(BAR_TITLE_W * index as f32), px(super::MENU_BAR_H));
        let map = &view.map;
        let has_target = map.selection().is_some() || !map.marks().is_empty();
        let entries = match index {
            0 => vec![
                item("開新檔案", "Ctrl+N", true, Cmd::New),
                item("開啟舊檔...", "Ctrl+O", true, Cmd::Open),
                item("儲存", "Ctrl+S", true, Cmd::Save),
                item("另存新檔...", "Ctrl+Shift+S", true, Cmd::SaveAs),
                Entry::Sep,
                item("結束", "Alt+F4", true, Cmd::Exit),
            ],
            1 => vec![
                item("復原", "Ctrl+Z", map.doc.can_undo(), Cmd::Undo),
                item("重做", "Ctrl+Y", map.doc.can_redo(), Cmd::Redo),
                Entry::Sep,
                item("剪下", "Ctrl+X", has_target, Cmd::Cut),
                item("複製", "Ctrl+C", has_target, Cmd::Copy),
                item("貼上", "Ctrl+V", view.has_clipboard_nodes(cx), Cmd::Paste(PasteMode::After)),
                item("刪除", "Del", has_target, Cmd::Delete),
                item("全選", "Ctrl+A", true, Cmd::SelectAll),
                Entry::Sep,
                item("插入", "Enter", map.selection().is_some(), Cmd::InsertAfter),
            ],
            2 => vec![
                check("顯示編號", "Shift+Alt+I", map.show_index, Cmd::ToggleIndex),
                check("顯示子節點數", "Shift+Alt+N", map.show_child_count, Cmd::ToggleChildCount),
                Entry::Sep,
                item("放大", "Ctrl++", map.zoom_percent < 500.0, Cmd::ZoomIn),
                item("縮小", "Ctrl+-", map.zoom_percent > 20.0, Cmd::ZoomOut),
                item("重設縮放", "Ctrl+0", true, Cmd::ZoomReset),
                item("符合視窗", "Ctrl+Alt+0", true, Cmd::ZoomFit),
            ],
            _ => vec![
                item("匯入...", "", true, Cmd::Import),
                item("匯出 > 樹狀文字 (.txt)...", "", true, Cmd::ExportText),
                item("匯出 > 表格 (.csv)...", "", true, Cmd::ExportCsv),
                item("匯出 > 圖片 (.png)...", "", true, Cmd::ExportImage),
                item("匯出 > 網頁 (.html)...", "", true, Cmd::ExportHtml),
            ],
        };
        let mut menu = OpenMenu { pos, entries, target: None, bar_index: Some(index), highlight: None };
        if keyboard {
            menu.move_highlight(1);
        }
        menu
    }

    /// 反白往下（`step` = 1）或往上（-1）移到下一個可用項目，頭尾相接。
    pub fn move_highlight(&mut self, step: isize) {
        let n = self.entries.len() as isize;
        let mut i = self.highlight.map_or(if step > 0 { -1 } else { n }, |h| h as isize);
        for _ in 0..n {
            i = (i + step).rem_euclid(n);
            if matches!(self.entries[i as usize], Entry::Item { enabled: true, .. }) {
                self.highlight = Some(i as usize);
                return;
            }
        }
    }

    /// 反白項目的指令。
    pub fn highlighted_cmd(&self) -> Option<Cmd> {
        match self.entries.get(self.highlight?)? {
            Entry::Item { enabled: true, cmd, .. } => Some(*cmd),
            _ => None,
        }
    }

    /// 右鍵選單；`target` 是點到的節點，點在空白處時是選取節點。
    pub fn context(view: &MapView, target: Option<NodeId>, on_empty: bool, pos: Point<Pixels>, cx: &App) -> Self {
        let map = &view.map;
        let tree = map.doc.tree();
        let mut entries = vec![
            item("復原", "Ctrl+Z", map.doc.can_undo(), Cmd::Undo),
            item("重做", "Ctrl+Y", map.doc.can_redo(), Cmd::Redo),
        ];
        // 只在右鍵按在空白處時出現；放在前面，選單很長時也看得到。
        if on_empty {
            entries.extend([Entry::Sep, item("另存圖片...", "", true, Cmd::SaveImage)]);
        }
        if let Some(t) = target.filter(|&t| tree.contains(t)) {
            let drawn = map.is_drawn(t);
            let objects = view.objects(Some(t));
            let any_kids = objects.iter().any(|&n| tree.has_children(n));
            let has_doc = tree.uid(t).is_some_and(|u| map.docs.contains(&u));
            let clip = view.has_clipboard_nodes(cx) || map.cut.is_some();
            let parent = tree.parent(t).unwrap_or(crate::tree::ROOT);
            let sib_ok = clip && !map.in_cut_subtree(parent);
            let child_ok = clip && !tree.has_children(t) && !map.in_cut_subtree(t);
            entries.extend([
                Entry::Sep,
                item("插入之前", "Ctrl+Shift+I", drawn, Cmd::InsertBefore),
                item("插入之後", "Ctrl+I", drawn, Cmd::InsertAfter),
                item("插入子項", "Tab", drawn, Cmd::InsertChild),
                item("重新命名", "F2", drawn, Cmd::Rename),
                item(if has_doc { "開啟文件" } else { "建立文件" }, "Ctrl+Enter", true, Cmd::OpenDoc),
                item("群組", "Ctrl+G", drawn, Cmd::Group),
                Entry::Sep,
                item("複製", "Ctrl+C", true, Cmd::Copy),
                item("複製(路徑)", "Ctrl+Shift+C", true, Cmd::CopyPath),
                item("剪下", "Ctrl+X", true, Cmd::Cut),
                item("貼上之前", "Ctrl+Shift+V", sib_ok, Cmd::Paste(PasteMode::Before)),
                item("貼上之後", "Ctrl+V", sib_ok, Cmd::Paste(PasteMode::After)),
                item("貼上作為子節點", "Ctrl+Alt+V", child_ok, Cmd::Paste(PasteMode::Child)),
                Entry::Sep,
                item("刪除", "Del", true, Cmd::Delete),
                Entry::Sep,
                item("全部展開", "*", any_kids, Cmd::ExpandAll),
                item("全部摺疊", "/", any_kids, Cmd::CollapseAll),
            ]);
        }
        entries.extend([
            Entry::Sep,
            check("顯示編號", "Shift+Alt+I", map.show_index, Cmd::ToggleIndex),
            check("顯示子節點數", "Shift+Alt+N", map.show_child_count, Cmd::ToggleChildCount),
            item("符合視窗", "Ctrl+Alt+0", true, Cmd::ZoomFit),
            item("重設縮放", "Ctrl+0", true, Cmd::ZoomReset),
            item("放大", "Ctrl++", map.zoom_percent < 500.0, Cmd::ZoomIn),
            item("縮小", "Ctrl+-", map.zoom_percent > 20.0, Cmd::ZoomOut),
        ]);
        OpenMenu { pos, entries, target, bar_index: None, highlight: None }
    }
}

pub fn menu_bar(view: &MapView, cx: &mut Context<MapView>) -> impl IntoElement {
    let open = view.menu.as_ref().and_then(|m| m.bar_index);
    div()
        .h(px(super::MENU_BAR_H))
        .flex()
        .flex_row()
        .items_center()
        .bg(rgb(0xf5f5f5))
        .border_b_1()
        .border_color(rgb(0xd8d8d8))
        .text_size(px(13.))
        .children(BAR_TITLES.iter().enumerate().map(|(i, (title, _))| {
            div()
                .id(("menu-title", i))
                .h_full()
                .w(px(BAR_TITLE_W))
                .flex()
                .items_center()
                .justify_center()
                .when(open == Some(i), |d| d.bg(rgb(0xcce4f7)))
                .hover(|s| s.bg(rgb(0xe5f1fb)))
                .child(title.to_string())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        this.commit_edit(false, window, cx);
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
                    if let Some(open) = this.menu.as_ref().and_then(|m| m.bar_index)
                        && open != i
                    {
                        this.menu = Some(OpenMenu::bar(this, i, false, cx));
                        cx.notify();
                    }
                }))
        }))
}

pub fn render_open(m: &OpenMenu, view: &MapView, cx: &mut Context<MapView>) -> impl IntoElement {
    let _ = view;
    let target = m.target;
    let rows = m.entries.iter().enumerate().map(|(i, e)| match e {
        Entry::Sep => div().my(px(3.)).h(px(1.)).bg(rgb(0xdddddd)).into_any_element(),
        Entry::Item { label, shortcut, enabled, checked, cmd } => {
            let cmd = *cmd;
            let enabled = *enabled;
            div()
                .id(("menu-item", i))
                .flex()
                .flex_row()
                .items_center()
                .h(px(24.))
                .px(px(6.))
                .gap(px(6.))
                .when(m.highlight == Some(i), |d| d.bg(rgb(0xcce4f7)))
                .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                    if let Some(open) = this.menu.as_mut() {
                        let h = enabled.then_some(i);
                        if open.highlight != h {
                            open.highlight = h;
                            cx.notify();
                        }
                    }
                }))
                .text_color(if enabled { black() } else { rgb(0xa0a0a0).into() })
                .child(div().w(px(14.)).child(if checked == &Some(true) { "✓" } else { "" }))
                .child(div().flex_1().whitespace_nowrap().child(label.clone()))
                .child(div().pl(px(24.)).text_color(rgb(0x707070)).child(*shortcut))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseUpEvent, window, cx| {
                        if !enabled {
                            return;
                        }
                        this.menu = None;
                        // 等選單關閉後才執行（§8.7）。
                        cx.defer_in(window, move |this, window, cx| this.run(cmd, target, window, cx));
                        cx.notify();
                    }),
                )
                .into_any_element()
        }
    });
    let mut pos = m.pos;
    pos.x = pos.x.max(px(0.));
    div()
        .absolute()
        .size_full()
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
            anchored().position(pos).snap_to_window().child(
                div()
                    .min_w(px(220.))
                    .py(px(3.))
                    .bg(white())
                    .border_1()
                    .border_color(rgb(0xa0a0a0))
                    .shadow_md()
                    .text_size(px(13.))
                    .children(rows),
            ),
        )
}
