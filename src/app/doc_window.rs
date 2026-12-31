//! 節點文件的視窗（§10.9）：同一張卡片有編輯與預覽兩種模式，按「存檔」才寫出檔案。

use std::path::Path;
use std::sync::Arc;

use gpui_kit::base::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::base::text::{RangeHighlight, TextView, TextViewState, TextViewStyle};
use gpui_kit::*;

use super::files::{Overlay, SAVED, always_scrollbar, dialog_button};
use super::{MapView, html_export, paint, search_list};
use crate::docs::{self, DocText};
use crate::formats::html::markdown::is_local;
use crate::search;
use crate::tree::NodeId;

type Then = Box<dyn FnOnce(&mut MapView, &mut Window, &mut Context<MapView>)>;
type SaveThen = Box<dyn FnOnce(&mut MapView, bool, &mut Window, &mut Context<MapView>)>;

pub struct DocWindow {
    node: NodeId,
    /// 上次讀出或存檔時的檔案內容。
    file: DocText,
    /// 第一次進入編輯模式才建立；切到預覽時留著，保住游標與復原紀錄。
    input: Option<Entity<TextareaState>>,
    /// 有值就是預覽模式。
    preview: Option<Entity<TextViewState>>,
    dirty: bool,
    /// 搜尋中開啟時，第幾處符合的文字是目前這一個；捲到那裡之後 `found_shown` 為 true。
    found: usize,
    found_shown: bool,
    /// 等預覽解析完再上色。
    _found_sub: Option<Subscription>,
    _sub: Option<Subscription>,
}

impl DocWindow {
    fn text(&self, cx: &App) -> String {
        match &self.input {
            Some(input) => input.read(cx).value().to_string(),
            None => self.file.text.clone(),
        }
    }

    /// 檔案存在而且和畫面上的內容一致，才能交給外部程式。
    fn can_open_external(&self) -> bool {
        self.file.raw.is_some() && !self.dirty
    }
}

/// 標題、內容、左下與右下的按鈕。
pub(super) type DialogParts = (String, AnyElement, Vec<AnyElement>, Vec<AnyElement>);

/// 預覽中用方向鍵與翻頁鍵捲動；回傳 true 表示是這些鍵。
pub(super) fn scroll_preview(list: &ListState, key: &str) -> bool {
    let page = list.viewport_bounds().size.height * 0.9;
    match key {
        "up" => list.scroll_by(px(-60.)),
        "down" => list.scroll_by(px(60.)),
        "pageup" => list.scroll_by(-page),
        "pagedown" => list.scroll_by(page),
        _ => return false,
    }
    true
}

/// 文件與匯出 Markdown 共用的預覽外觀。
pub(super) fn markdown_view(state: &Entity<TextViewState>) -> TextView {
    let style = TextViewStyle::default()
        .with_link(rgb(0x0563c1).into())
        .with_selection(paint::color_a(paint::ACCENT, 0.35));
    TextView::new(state).scrollable(true).style(style)
}

impl MapView {
    fn doc_window(&self) -> Option<&DocWindow> {
        match &self.overlay {
            Some(Overlay::Doc(d)) => Some(d),
            _ => None,
        }
    }

    fn doc_window_mut(&mut self) -> Option<&mut DocWindow> {
        match &mut self.overlay {
            Some(Overlay::Doc(d)) => Some(d),
            _ => None,
        }
    }

    pub(super) fn has_doc(&self, node: NodeId) -> bool {
        let uid = self.map.doc.tree().uid(node);
        uid.is_some_and(|u| self.map.docs.contains(&u))
    }

    /// 讀出節點文件；讀不到時顯示錯誤，並重新整理哪些節點有文件（可能在程式外被刪了）。
    fn read_node_doc(
        &mut self,
        node: NodeId,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<DocText> {
        let (dir, uid) = (self.docs_dir()?, self.map.doc.tree().uid(node)?);
        match docs::read_doc(&dir, uid) {
            Ok(file) => Some(file),
            Err(msg) => {
                self.refresh_docs();
                self.alert(title, &msg, window, cx, |_, _, _| {});
                cx.notify();
                None
            }
        }
    }

    fn show_doc(&mut self, node: NodeId, file: DocText) {
        self.overlay = Some(Overlay::Doc(DocWindow {
            node,
            file,
            input: None,
            preview: None,
            dirty: false,
            found: 0,
            found_shown: false,
            _found_sub: None,
            _sub: None,
        }));
    }

    /// 預覽節點文件：沒有文件就不動作。
    pub(super) fn preview_doc(
        &mut self,
        node: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_doc_at(node, 0, window, cx);
    }

    /// 預覽節點文件；搜尋中會捲到第 `found` 處符合的文字。
    pub(super) fn preview_doc_at(
        &mut self,
        node: NodeId,
        found: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_doc(node)
            && let Some(file) = self.read_node_doc(node, "預覽文件", window, cx)
        {
            self.show_doc(node, file);
            if let Some(d) = self.doc_window_mut() {
                d.found = found;
            }
            self.show_preview(window, cx);
        }
    }

    /// 編輯節點文件；沒有文件時先填好標題，存檔才建立檔案。
    pub(super) fn edit_doc(&mut self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let file = if self.has_doc(node) {
            match self.read_node_doc(node, "編輯文件", window, cx) {
                Some(file) => file,
                None => return,
            }
        } else {
            DocText::new(self.map.doc.tree().name(node))
        };
        self.show_doc(node, file);
        self.show_editor(window, cx);
    }

    /// 用系統預設的程式開啟已經存在的文件。
    pub(super) fn open_external(
        &mut self,
        node: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(dir), Some(uid)) = (self.docs_dir(), self.map.doc.tree().uid(node)) else {
            return;
        };
        let path = docs::doc_path(&dir, uid);
        if path.is_file() {
            cx.open_with_system(&path);
        } else if self.has_doc(node) {
            self.refresh_docs();
            let msg = format!("找不到文件：{}", path.display());
            self.alert("外部開啟", &msg, window, cx, |_, _, _| {});
        }
        cx.notify();
    }

    fn show_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.doc_window_mut() else {
            return;
        };
        let text = d.text(cx);
        // 這裡就開始解析，不等到下一次繪製。
        d.preview = Some(cx.new(|cx| TextViewState::markdown(&text, cx)));
        window.focus(&self.focus, cx);
        self.mark_found(cx);
        cx.notify();
    }

    /// 搜尋文件內容時，把預覽裡符合的文字上色，第一次顯示時捲到目前這一處。
    fn mark_found(&mut self, cx: &mut Context<Self>) {
        let Some(re) = self.search_doc_pattern() else {
            return;
        };
        let Some(d) = self.doc_window_mut() else {
            return;
        };
        let Some(state) = d.preview.clone() else {
            return;
        };
        let text = d.text(cx);
        let (current, reveal) = (d.found, !d.found_shown);
        let done = state.update(cx, |view, cx| {
            let shown = view.rendered_text();
            // 長文件在背景解析，還沒好就等下一次通知。
            if shown.source() != text {
                return false;
            }
            let (back, current_back) = search_list::preview_colors();
            // 只出現在原始碼的文字（例如連結的網址）在預覽裡沒有對應的位置。
            let marks: Vec<_> = search::doc_matches(&re, &text)
                .into_iter()
                .enumerate()
                .filter_map(|(i, r)| Some((i, shown.range_for_source(r)?)))
                .collect();
            let _ = view.set_range_highlights(
                marks.iter().map(|(i, r)| {
                    let color = if *i == current { current_back } else { back };
                    RangeHighlight::new(r.clone(), color)
                }),
                cx,
            );
            if reveal && let Some((_, r)) = marks.iter().find(|(i, _)| *i >= current) {
                let _ = view.reveal_range(r.clone(), cx);
            }
            true
        });
        let sub = (!done).then(|| cx.observe(&state, |this, _, cx| this.mark_found(cx)));
        if let Some(d) = self.doc_window_mut() {
            d.found_shown |= done;
            d._found_sub = sub;
        }
    }

    fn show_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.doc_window_mut() else {
            return;
        };
        if !d.file.utf8 {
            // 看得到替代字元，存回去會毀掉原本的內容。
            let preview = d.preview.is_some();
            if !preview {
                self.overlay = None;
            }
            self.alert(
                "編輯文件",
                "這份文件不是 UTF-8 編碼，在這裡編輯會弄壞內容。請用「外部開啟」編輯。",
                window,
                cx,
                |_, _, _| {},
            );
            cx.notify();
            return;
        }
        d.preview = None;
        if let Some(input) = &d.input {
            input.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        let (text, is_new) = (d.file.text.clone(), d.file.raw.is_none());
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(true);
            state.set_editor_style(super::editor_style());
            state.set_scrollbar_renderer(Some(always_scrollbar()));
            state.set_value(text, window, cx);
            // 新文件從標題下一行開始寫，舊文件從頭看。
            let at = if is_new { state.value().len() } else { 0 };
            state.set_selected_range(at..at, cx);
            state
        });
        let sub = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(d) = this.doc_window_mut()
            {
                d.dirty = input.read(cx).value().as_ref() != d.file.text;
                cx.notify();
            }
        });
        // 以文字框實際收下的內容當基準，復原到最初時才會算沒有修改。
        let base = input.read(cx).value().to_string();
        input.update(cx, |s, cx| s.focus(window, cx));
        if let Some(d) = self.doc_window_mut() {
            d.file.text = base;
            d.input = Some(input);
            d._sub = Some(sub);
        }
        cx.notify();
    }

    fn toggle_doc_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.doc_window() {
            Some(d) if d.preview.is_some() => self.show_editor(window, cx),
            Some(_) => self.show_preview(window, cx),
            None => {}
        }
    }

    /// 存檔；`then` 收到有沒有存成。心智圖沒存過時先存心智圖，檔案被別的程式改過時先問。
    fn save_doc(&mut self, window: &mut Window, cx: &mut Context<Self>, then: SaveThen) {
        let Some(d) = self.doc_window() else {
            return then(self, false, window, cx);
        };
        if !d.dirty {
            return then(self, true, window, cx);
        }
        let Some(dir) = self.docs_dir() else {
            self.ask(
                PromptLevel::Info,
                "儲存文件",
                "文件放在心智圖旁邊，要先儲存心智圖。要現在存檔嗎？",
                &["是", "取消"],
                window,
                cx,
                move |this, answer, window, cx| {
                    if answer != 0 {
                        return then(this, false, window, cx);
                    }
                    this.save(false, window, cx, move |this, saved, window, cx| {
                        if saved && this.docs_dir().is_some() {
                            this.save_doc(window, cx, then);
                        } else {
                            then(this, false, window, cx);
                        }
                    });
                },
            );
            return;
        };
        let Some(uid) = self.map.doc.tree().uid(d.node) else {
            return then(self, false, window, cx);
        };
        let on_disk = std::fs::read(docs::doc_path(&dir, uid)).ok();
        if on_disk.is_some() && on_disk != d.file.raw {
            self.ask(
                PromptLevel::Warning,
                "儲存文件",
                "這份文件在別的程式裡改過了。要用這裡的內容覆蓋嗎？",
                &["覆蓋", "取消"],
                window,
                cx,
                move |this, answer, window, cx| {
                    let ok = answer == 0 && this.write_doc(window, cx);
                    then(this, ok, window, cx);
                },
            );
            return;
        }
        let ok = self.write_doc(window, cx);
        then(self, ok, window, cx);
    }

    fn write_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (Some(dir), Some(d)) = (self.docs_dir(), self.doc_window()) else {
            return false;
        };
        let Some(uid) = self.map.doc.tree().uid(d.node) else {
            return false;
        };
        let text = d.text(cx);
        let bytes = d.file.encode(&text);
        if let Err(msg) = docs::write_doc(&dir, uid, &bytes) {
            self.alert("儲存文件", &msg, window, cx, |_, _, _| {});
            return false;
        }
        if let Some(d) = self.doc_window_mut() {
            d.file.raw = Some(bytes);
            d.file.text = text;
            d.dirty = false;
        }
        self.forget_search_docs();
        if self.map.docs.insert(uid) {
            self.relayout(window);
        }
        self.refresh_search();
        self.show_notice(SAVED, cx);
        true
    }

    /// 離開文件視窗再做 `then`：有未存的修改先問，取消或存檔失敗就留在原處。
    pub(super) fn leave_doc(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(d) = self.doc_window() else {
            return then(self, window, cx);
        };
        if !d.dirty {
            self.close_overlay(window, cx);
            return then(self, window, cx);
        }
        let then: Then = Box::new(then);
        let message = format!("是否要儲存「{}」的文件？", self.map.doc.tree().name(d.node));
        self.ask(
            PromptLevel::Warning,
            "儲存文件",
            &message,
            &["是", "否", "取消"],
            window,
            cx,
            move |this, answer, window, cx| match answer {
                0 => this.save_doc(
                    window,
                    cx,
                    Box::new(move |this, saved, window, cx| {
                        if saved {
                            this.close_overlay(window, cx);
                            then(this, window, cx);
                        }
                    }),
                ),
                1 => {
                    this.close_overlay(window, cx);
                    then(this, window, cx);
                }
                _ => {}
            },
        );
    }

    /// 文件有未存的修改。
    pub(super) fn doc_dirty(&self) -> bool {
        self.doc_window().is_some_and(|d| d.dirty)
    }

    /// 文件視窗的按鍵；回傳 true 表示處理了，其他按鍵留給文字框。
    pub(super) fn doc_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(d) = self.doc_window() else {
            return false;
        };
        let preview = d.preview.clone();
        let m = e.keystroke.modifiers;
        let ctrl_only = m.control && !m.shift && !m.alt && !m.platform;
        match e.keystroke.key.as_str() {
            // 按住不放的自動重複不算，免得剛打開就關掉或來回切換。
            "p" | "s" if ctrl_only && e.is_held => return true,
            "p" if ctrl_only => {
                self.toggle_doc_mode(window, cx);
                return true;
            }
            "s" if ctrl_only => {
                self.save_doc(window, cx, Box::new(|_, _, _, _| {}));
                return true;
            }
            "enter" if ctrl_only && preview.is_some() => {
                self.show_editor(window, cx);
                return true;
            }
            "escape" if !m.modified() => {
                self.leave_doc(window, cx, |_, _, _| {});
                return true;
            }
            _ => {}
        }
        let Some(preview) = preview.filter(|_| !m.modified()) else {
            return false;
        };
        let list = preview.read(cx).list_state().clone();
        match e.keystroke.key.as_str() {
            "space" if e.is_held => {}
            "space" => self.leave_doc(window, cx, |_, _, _| {}),
            key if scroll_preview(&list, key) => {}
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn render_doc(&self, d: &DocWindow, cx: &mut Context<Self>) -> DialogParts {
        let name = self.map.doc.tree().name(d.node);
        let title = if d.dirty {
            format!("{name} ●")
        } else {
            name.to_string()
        };
        let body = div()
            .flex_1()
            .min_h_0()
            .p(px(8.))
            .border_1()
            .border_color(rgb(0xd0d0d0))
            .text_size(px(15.));
        let body = match (&d.preview, &d.input) {
            (Some(state), _) => {
                let dir = self.docs_dir();
                body.line_height(relative(1.6))
                    .child(markdown_view(state).image_source(move |url| match &dir {
                        Some(dir) if is_local(url) => {
                            let path = url.split(['#', '?']).next().unwrap_or(url);
                            let file = dir.join(html_export::percent_decode(path));
                            Arc::<Path>::from(file).into()
                        }
                        _ => url.clone().into(),
                    }))
            }
            (None, Some(input)) => body
                .font_family(super::FONT_FAMILY)
                .line_height(relative(1.4))
                .child(Textarea::new(input)),
            (None, None) => body,
        };
        let mode = if d.preview.is_some() {
            "編輯"
        } else {
            "預覽"
        };
        let (dirty, external, node) = (d.dirty, d.can_open_external(), d.node);
        let left = vec![
            dialog_button("doc-mode", mode, true)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_doc_mode(window, cx)))
                .into_any_element(),
        ];
        let right = vec![
            dialog_button("doc-save", "存檔", dirty)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.save_doc(window, cx, Box::new(|_, _, _, _| {}));
                }))
                .into_any_element(),
            dialog_button("doc-external", "外部開啟", external)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.doc_window().is_some_and(|d| d.can_open_external()) {
                        this.close_overlay(window, cx);
                        this.open_external(node, window, cx);
                    }
                }))
                .into_any_element(),
            dialog_button("doc-close", "關閉", true)
                .on_click(
                    cx.listener(|this, _, window, cx| this.leave_doc(window, cx, |_, _, _| {})),
                )
                .into_any_element(),
        ];
        (title, body.into_any_element(), left, right)
    }
}
