//! 開檔、存檔、匯入、匯出與未存確認（§10.4～§10.8）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::input::{Textarea, TextareaState};
use gpui_kit::base::text::TextViewState;
use gpui_kit::base::{Scrollbar, ScrollbarHandle, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::MapView;
use super::doc_window::{DialogParts, DocWindow, scroll_preview};
use super::html_export::{self, HtmlJob};
use super::image::{self, Png};
use super::markdown_export::{self, MarkdownJob};
use super::menu::Import;
use crate::docs;
use crate::document::{Document, UNTITLED};
use crate::formats::{Warnings, csv, native, outline, tree_text};
use crate::tree::{NodeId, ROOT, Tree, Uid};

/// 應用程式內的模態視窗。
pub enum Overlay {
    Import(Import, Entity<TextareaState>),
    /// 大綱、樹狀圖或 Markdown 的預覽：唯讀、可選取、可捲動。
    Text {
        kind: TextExport,
        text: SharedString,
        input: Entity<TextareaState>,
        markdown: Option<MarkdownPreview>,
    },
    /// 表格的預覽。
    Table(TablePreview),
    Image {
        png: Arc<Png>,
        image: Arc<Image>,
        scroll: ScrollHandle,
    },
    /// 節點文件的編輯與預覽（§10.9）。
    Doc(DocWindow),
}

/// 匯出 Markdown 的視窗比其他文字多一個預覽模式。
pub struct MarkdownPreview {
    /// 存檔時路徑要依存檔位置重寫，和畫面上的文字不同。
    job: Rc<MarkdownJob>,
    view: Entity<TextViewState>,
    /// 正在看原始碼。
    source: bool,
}

const TABLE_TITLE: &str = "匯出表格";
const TABLE_ROW_H: f32 = 24.0;
const TABLE_CELL_PAD: f32 = 8.0;
const TABLE_MAX_COL_W: f32 = 320.0;
/// 右邊與下面留給捲軸的空間，捲到底時不會蓋住內容。
const TABLE_SCROLLBAR_ROOM: f32 = 14.0;
const COPIED: &str = "✓ 複製成功";
pub(super) const SAVED: &str = "✓ 存檔成功";
/// 成功提示顯示多久。
const NOTICE_SHOWN: Duration = Duration::from_secs(2);

pub struct TablePreview {
    /// 第一列是表頭。
    rows: Rc<Vec<Vec<String>>>,
    widths: Rc<Vec<f32>>,
    /// 左右捲動整張表（含表頭）；上下只捲資料列。
    across: ScrollHandle,
    down: UniformListScrollHandle,
}

/// 表格上下捲軸：資料列和整張表一樣寬，右緣常在畫面外，所以左右位置改用外框的。
#[derive(Clone)]
struct TableDown {
    across: ScrollHandle,
    down: UniformListScrollHandle,
}

impl ScrollbarHandle for TableDown {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let (frame, mut rows) = (self.across.bounds(), self.down.viewport_bounds());
        rows.origin.x = frame.origin.x;
        rows.size.width = frame.size.width;
        rows
    }
    fn offset(&self) -> Point<Pixels> {
        self.down.offset()
    }
    fn set_offset(&self, offset: Point<Pixels>) {
        ScrollbarHandle::set_offset(&self.down, offset);
    }
    fn content_size(&self) -> Size<Pixels> {
        self.down.content_size()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum TextExport {
    Outline,
    Tree,
    Markdown,
}

impl TextExport {
    fn title(self) -> &'static str {
        match self {
            TextExport::Outline => "匯出大綱",
            TextExport::Tree => "匯出樹狀圖",
            TextExport::Markdown => "匯出 Markdown",
        }
    }
    fn filters(self) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            TextExport::Markdown => &[("Markdown", &["md"]), ("所有檔案", &["*"])],
            _ => &[("文字檔", &["txt"]), ("所有檔案", &["*"])],
        }
    }
}

/// 加上 BOM：讓 Excel 與舊版記事本認得是 UTF-8。
fn with_bom(text: &str) -> Vec<u8> {
    [b"\xEF\xBB\xBF", text.as_bytes()].concat()
}

/// 表格存檔的分隔符號：副檔名是 `.txt` 就用 Tab，其他用逗號。
fn table_delimiter(path: &Path) -> char {
    match path.extension() {
        Some(e) if e.eq_ignore_ascii_case("txt") => '\t',
        _ => ',',
    }
}

/// 表格的一列；表頭用灰底。
fn table_row(cells: &[String], widths: &[f32], header: bool) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .h(px(TABLE_ROW_H))
        .children(cells.iter().zip(widths).map(|(cell, &w)| {
            div()
                .flex_none()
                .w(px(w))
                .h_full()
                .px(px(TABLE_CELL_PAD))
                .flex()
                .items_center()
                .border_r_1()
                .border_b_1()
                .border_color(rgb(0xd0d0d0))
                .when(header, |d| d.bg(rgb(0xf0f0f0)))
                .child(div().w_full().truncate().child(cell.clone()))
        }))
}

impl Import {
    fn title(self) -> &'static str {
        match self {
            Import::Outline => "匯入大綱",
            Import::Csv => "匯入 CSV",
        }
    }
    /// 對話框一開始的內容。
    fn sample(self) -> &'static str {
        match self {
            Import::Outline => "",
            Import::Csv => "Level1,Level2,Level3\n",
        }
    }
    fn parse(self, text: &str) -> (Tree, Warnings) {
        match self {
            Import::Outline => outline::parse(text),
            Import::Csv => csv::parse(text, false),
        }
    }
}

/// 總是顯示的捲軸（預設只在捲動時短暫出現）。
pub(super) fn always_scrollbar() -> gpui_kit::base::input::EditorScrollbarRenderer {
    Rc::new(|context, _, _| {
        Scrollbar::new(&context)
            .axis(context.axis())
            .mode(ScrollbarMode::Always)
            .into_any_element()
    })
}

pub fn is_openable(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    matches!(ext.as_deref(), Some("mindmap" | "csv")) && path.is_file()
}

/// 絕對路徑，Windows 上統一成反斜線（檔案對話框不接受 `/` 的預設資料夾）。
pub fn normalize_path(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if cfg!(windows) {
        PathBuf::from(abs.to_string_lossy().replace('/', "\\"))
    } else {
        abs
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

type Then = Box<dyn FnOnce(&mut MapView, &mut Window, &mut Context<MapView>)>;
type SaveThen = Box<dyn FnOnce(&mut MapView, bool, &mut Window, &mut Context<MapView>)>;

impl MapView {
    /// 未存確認（§10.8）：是／否／取消。
    pub(super) fn confirm_unsaved(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.commit_edit(false, window, cx);
        if !self.map.doc.dirty {
            then(self, window, cx);
            return;
        }
        let then: Then = Box::new(then);
        let message = format!("是否要儲存「{}」的變更？", self.map.doc.display_name);
        self.ask(
            PromptLevel::Warning,
            "MindMap",
            &message,
            &["是", "否", "取消"],
            window,
            cx,
            move |this, answer, window, cx| match answer {
                0 => this.save(false, window, cx, move |this, saved, window, cx| {
                    if saved {
                        then(this, window, cx);
                    }
                }),
                1 => then(this, window, cx),
                _ => {}
            },
        );
    }

    /// 換上新的文件（§10.5「載入樹」）；`expanded` 是一開始就展開的節點。
    pub(super) fn load_document(
        &mut self,
        doc: Document,
        expanded: &HashSet<Uid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit = None;
        self.gesture = super::Gesture::None;
        self.map.replace_document(doc);
        self.map.expand_uids(expanded);
        self.origin = (0.0, 0.0);
        self.refresh_docs();
        self.relayout(window);
        self.update_title(window);
        cx.notify();
    }

    pub(super) fn load_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = &normalize_path(path);
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                let is_csv = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
                let msg = if is_csv {
                    format!("CSV 讀取失敗：{e}")
                } else {
                    e.to_string()
                };
                // 開不了的檔案（例如已經刪掉）從最近開啟的清單拿掉。
                super::recent::remove(path);
                self.alert("開啟", &msg, window, cx, |_, _, _| {});
                return;
            }
        };
        let is_csv = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("csv"));
        let (doc, expanded, warnings) = if is_csv {
            let text = csv::decode(&bytes);
            let mut warnings = Warnings::default();
            if text.trim().is_empty() {
                warnings.push(format!("CSV 是空的：{}", path.display()));
            }
            let (tree, w) = csv::parse(&text, !text.trim().is_empty());
            warnings.extend(w);
            (
                Document::from_tree(tree, None, file_name(path), Some(path.to_path_buf())),
                HashSet::new(),
                warnings,
            )
        } else {
            match native::read(&String::from_utf8_lossy(&bytes)) {
                Ok((tree, expanded, w)) => (
                    Document::from_tree(tree, Some(path.to_path_buf()), file_name(path), None),
                    expanded,
                    w,
                ),
                Err(msg) => {
                    self.alert("開啟", &msg, window, cx, |_, _, _| {});
                    return;
                }
            }
        };
        self.load_document(doc, &expanded, window, cx);
        super::recent::add(path);
        if !warnings.is_empty() {
            self.alert("開啟", &warnings.joined(), window, cx, |_, _, _| {});
        }
    }

    pub(super) fn open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_unsaved(window, cx, |_, window, cx| {
            cx.spawn_in(window, async move |this, cx| {
                let picked = rfd::AsyncFileDialog::new()
                    .set_title("開啟")
                    .add_filter("MindMap 與 CSV", &["mindmap", "csv"])
                    .add_filter("MindMap", &["mindmap"])
                    .add_filter("CSV", &["csv"])
                    .add_filter("所有檔案", &["*"])
                    .pick_file()
                    .await
                    .map(|h| h.path().to_path_buf());
                if let Some(path) = picked {
                    let _ =
                        this.update_in(cx, |this, window, cx| this.load_path(&path, window, cx));
                }
            })
            .detach();
        });
    }

    /// §10.5 的預設檔名（副檔名 `ext`）與資料夾。
    fn default_target(&self, ext: &str) -> (String, Option<PathBuf>) {
        let doc = &self.map.doc;
        let stem = if let Some(p) = &doc.file_path {
            p.file_stem().map(|s| s.to_string_lossy().into_owned())
        } else if let Some(c) = &doc.csv_source {
            c.file_stem().map(|s| s.to_string_lossy().into_owned())
        } else {
            None
        };
        let stem = stem.unwrap_or_else(|| {
            format!("MindMap_{}", chrono::Local::now().format("%Y-%m-%d_%H%M%S"))
        });
        let dir = doc
            .file_path
            .as_deref()
            .or(doc.csv_source.as_deref())
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        (format!("{stem}.{ext}"), dir)
    }

    /// 存檔；`then` 收到有沒有存成。
    pub(super) fn save(
        &mut self,
        force_dialog: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.commit_edit(false, window, cx);
        if let (Some(path), false) = (self.map.doc.file_path.clone(), force_dialog) {
            let ok = self.write_to(&path, window, cx);
            then(self, ok, window, cx);
            return;
        }
        let then: SaveThen = Box::new(then);
        let (name, dir) = self.default_target("mindmap");
        cx.spawn_in(window, async move |this, cx| {
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_title("另存新檔")
                .add_filter("MindMap", &["mindmap"])
                .set_file_name(name);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            let picked = dialog.save_file().await.map(|h| h.path().to_path_buf());
            let _ = this.update_in(cx, |this, window, cx| {
                let ok = picked.is_some_and(|p| this.write_to(&p, window, cx));
                then(this, ok, window, cx);
            });
        })
        .detach();
    }

    /// 寫出 `.mindmap`：位置改變時先複製文件檔，再以暫存檔取代目標。
    fn write_to(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let path = &normalize_path(path);
        let old = self.map.doc.file_path.clone();
        let moved = old.as_deref() != Some(path);
        if moved
            && let Some(old) = &old
            && let Err(msg) = docs::copy_all(&docs::docs_dir(old), &docs::docs_dir(path))
        {
            self.alert("儲存", &msg, window, cx, |_, _, _| {});
            return false;
        }
        let text = native::write(self.map.doc.tree(), &self.map.expanded_uids());
        if let Err(msg) = docs::write_atomic(path, text.as_bytes()) {
            self.alert("儲存", &msg, window, cx, |_, _, _| {});
            return false;
        }
        let doc = &mut self.map.doc;
        doc.file_path = Some(path.to_path_buf());
        doc.display_name = file_name(path);
        doc.csv_source = None;
        doc.dirty = false;
        super::recent::add(path);
        if moved {
            self.refresh_docs();
            self.relayout(window);
        }
        self.update_title(window);
        self.show_notice(SAVED, cx);
        true
    }

    // ---- 匯入（§10.6）----

    pub(super) fn import(&mut self, kind: Import, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_unsaved(window, cx, move |this, window, cx| {
            let input = cx.new(|cx| {
                let mut s = TextareaState::new(window, cx);
                s.set_value(kind.sample().to_string(), window, cx);
                s
            });
            input.update(cx, |s, cx| {
                s.focus(window, cx);
                let end = s.text().len();
                let _ = end;
            });
            this.overlay = Some(Overlay::Import(kind, input));
            cx.notify();
        });
    }

    fn do_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Overlay::Import(kind, input)) = &self.overlay else {
            return;
        };
        let kind = *kind;
        let text = input.read(cx).value().to_string();
        let (tree, warnings) = kind.parse(&text);
        if tree.is_empty() {
            self.alert(kind.title(), "沒有可匯入的節點。", window, cx, |_, _, _| {});
            return;
        }
        let finish = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.overlay = None;
            let mut doc = Document::from_tree(tree, None, UNTITLED.into(), None);
            doc.dirty = true;
            this.load_document(doc, &HashSet::new(), window, cx);
            window.focus(&this.focus, cx);
        };
        if warnings.is_empty() {
            finish(self, window, cx);
        } else {
            let msg = format!("{}\n\n仍要匯入嗎？", warnings.joined());
            self.ask(
                PromptLevel::Warning,
                kind.title(),
                &msg,
                &["確定", "取消"],
                window,
                cx,
                move |this, answer, window, cx| {
                    if answer == 0 {
                        finish(this, window, cx);
                    }
                },
            );
        }
    }

    // ---- 匯出（§10.7）----

    /// 要匯出的樹：`part` 為 None 時是整份檔案，否則是選取項目的範圍（從共同祖先起算）。
    fn export_tree(&self, part: Option<&[NodeId]>) -> Tree {
        match part {
            Some(nodes) => self.map.doc.tree().selection_subtree(nodes).0,
            None => self.map.doc.tree().clone(),
        }
    }

    pub(super) fn export_csv(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        let rows = match csv::table(&self.export_tree(part.as_deref())) {
            Ok(rows) => rows,
            Err(msg) => {
                self.alert(TABLE_TITLE, &msg, window, cx, |_, _, _| {});
                return;
            }
        };
        // 每欄只量看起來最長的那一格：列數可能上萬，逐格量太慢。
        let looks =
            |s: &str| -> usize { s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum() };
        let widths = (0..rows[0].len())
            .map(|i| {
                let longest = rows.iter().map(|r| r[i].as_str()).max_by_key(|s| looks(s));
                let w = Self::text_width(window, longest.unwrap_or_default());
                (w.ceil() + 2.0 * TABLE_CELL_PAD + 2.0).min(TABLE_MAX_COL_W)
            })
            .collect();
        self.notice = None;
        self.overlay = Some(Overlay::Table(TablePreview {
            rows: Rc::new(rows),
            widths: Rc::new(widths),
            across: ScrollHandle::new(),
            down: UniformListScrollHandle::new(),
        }));
        cx.notify();
    }

    pub(super) fn export_outline(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        let text = outline::write(&self.export_tree(part.as_deref()));
        self.open_text_preview(TextExport::Outline, text, None, window, cx);
    }

    pub(super) fn export_text(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        let text = tree_text::write(&self.export_tree(part.as_deref()));
        self.open_text_preview(TextExport::Tree, text, None, window, cx);
    }

    /// 匯出 Markdown：上方大綱、下方節點文件。讀不到的文件略過，並列出是哪些節點。
    pub(super) fn export_markdown(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        let title = Path::new(&self.default_target("md").0)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (job, failed) = MarkdownJob::read(
            title,
            self.export_tree(part.as_deref()),
            self.docs_dir(),
            &self.map.docs,
        );
        let kind = TextExport::Markdown;
        self.open_text_preview(kind, job.text(None), Some(job), window, cx);
        if !failed.is_empty() {
            let msg = format!("讀不到下列節點的文件，已略過：\n{}", failed.join("\n"));
            self.alert(kind.title(), &msg, window, cx, |_, _, _| {});
        }
    }

    fn open_text_preview(
        &mut self,
        kind: TextExport,
        text: String,
        markdown: Option<MarkdownJob>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 預覽用 LF 顯示；儲存與複製用原本的 CRLF。
        let shown = text.replace("\r\n", "\n");
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(false);
            state.set_editor_style(super::editor_style());
            state.set_scrollbar_renderer(Some(always_scrollbar()));
            state.set_value(shown.clone(), window, cx);
            state.set_readonly(true, cx);
            state
        });
        let markdown = markdown.map(|job| MarkdownPreview {
            job: Rc::new(job),
            view: cx.new(|cx| TextViewState::markdown(&shown, cx)),
            source: false,
        });
        if markdown.is_some() {
            window.focus(&self.focus, cx);
        } else {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
        self.notice = None;
        self.overlay = Some(Overlay::Text {
            kind,
            text: text.into(),
            input,
            markdown,
        });
        cx.notify();
    }

    /// 放上剪貼簿，並在視窗左下顯示「複製成功」一會兒。
    fn copy_export(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_notice(COPIED, cx);
    }

    /// 顯示成功提示一會兒：有視窗時在視窗左下，沒有就在狀態列。
    pub(super) fn show_notice(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.notice_count += 1;
        let id = self.notice_count;
        self.notice = Some((id, text));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_SHOWN).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.is_some_and(|(shown, _)| shown == id) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn render_notice(&self) -> Option<AnyElement> {
        let (_, text) = self.notice?;
        Some(
            div()
                .flex()
                .items_center()
                .text_color(rgb(0x107c10))
                .child(text)
                .into_any_element(),
        )
    }

    /// 匯出檔寫完之後：成功顯示提示，失敗跳警告。
    fn export_saved(
        &mut self,
        title: &str,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => self.show_notice(SAVED, cx),
            Err(msg) => self.alert(title, &msg, window, cx, |_, _, _| {}),
        }
    }

    /// 匯出 Markdown 的視窗切換預覽與原始碼。
    fn toggle_markdown_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Overlay::Text {
            input,
            markdown: Some(m),
            ..
        }) = &mut self.overlay
        {
            m.source = !m.source;
            if m.source {
                input.update(cx, |s, cx| s.focus(window, cx));
            } else {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    /// 匯出 Markdown 視窗的按鍵；回傳 true 表示處理了。
    pub(super) fn markdown_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Overlay::Text {
            markdown: Some(m), ..
        }) = &self.overlay
        else {
            return false;
        };
        let mods = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "p" && mods.control && !mods.shift && !mods.alt && !mods.platform {
            // 按住不放的自動重複不算，免得來回切換。
            if !e.is_held {
                self.toggle_markdown_source(window, cx);
            }
            return true;
        }
        if m.source || mods.modified() || !scroll_preview(m.view.read(cx).list_state(), key) {
            return false;
        }
        cx.notify();
        true
    }

    /// 另存文字檔；`content` 依選好的路徑決定內容。
    fn save_text(
        &mut self,
        title: &'static str,
        filters: &'static [(&'static str, &'static [&'static str])],
        content: impl FnOnce(&Path) -> Vec<u8> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, dir) = self.default_target(filters[0].1[0]);
        cx.spawn_in(window, async move |this, cx| {
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_title(title)
                .set_file_name(name);
            for (name, exts) in filters {
                dialog = dialog.add_filter(*name, exts);
            }
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            if let Some(path) = dialog.save_file().await.map(|h| h.path().to_path_buf()) {
                let result = docs::write_atomic(&path, &content(&path));
                let _ = this.update_in(cx, |this, window, cx| {
                    this.export_saved(title, result, window, cx)
                });
            }
        })
        .detach();
    }

    /// 在背景畫出整張圖（`part` 有值時只畫選取項目的範圍），畫好後 `preview` 為 true 時開預覽，否則直接開另存對話框。
    pub(super) fn export_image(
        &mut self,
        preview: bool,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        self.relayout(window);
        let layout = match part {
            Some(nodes) => {
                let (mut sub, _) = self.map.part(&nodes);
                sub.relayout(&mut |s: &str| Self::text_width(window, s), self.line_height);
                (*sub.layout).clone()
            }
            // 畫面套用了待辦篩選時另外排一次：匯出一律包含全部節點。
            None if !self.map.task_filter.is_all() => self
                .map
                .export_layout(&mut |s: &str| Self::text_width(window, s), self.line_height),
            None => (*self.map.layout).clone(),
        };
        let title = if preview {
            "匯出圖片"
        } else {
            "另存圖片"
        };
        let pixel_scale = window.scale_factor();
        let offsets = image::run_offsets(&layout, &mut |s: &str| Self::text_width(window, s));
        let task =
            cx.background_spawn(async move { image::render(&layout, &offsets, pixel_scale) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(png) if preview => {
                    let image = Arc::new(Image::from_bytes(ImageFormat::Png, png.bytes.clone()));
                    this.notice = None;
                    this.overlay = Some(Overlay::Image {
                        png: Arc::new(png),
                        image,
                        scroll: ScrollHandle::new(),
                    });
                    cx.notify();
                }
                Ok(png) => this.save_png(Arc::new(png), title, window, cx),
                Err(msg) => this.alert(title, &msg, window, cx, |_, _, _| {}),
            });
        })
        .detach();
    }

    fn save_png(
        &mut self,
        png: Arc<Png>,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_bytes(title, "PNG", &["png"], png.bytes.clone(), window, cx);
    }

    /// 匯出網頁；有節點文件又有未存變更時先提醒存檔。
    pub(super) fn export_html(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        // mermaid 轉圖萬一 panic，發行版（panic = "abort"）會直接結束，所以有文件又有未存變更時先問要不要存檔。
        if !self.map.doc.dirty || self.map.docs.is_empty() {
            self.start_html_export(part, window, cx);
            return;
        }
        let message = format!(
            "匯出網頁會把節點文件裡的 mermaid 圖轉成圖片，遇到無法處理的圖時程式可能會直接結束。\n\n是否要先儲存「{}」的變更？",
            self.map.doc.display_name
        );
        self.ask(
            PromptLevel::Warning,
            "匯出網頁",
            &message,
            &["是", "否", "取消"],
            window,
            cx,
            move |this, answer, window, cx| match answer {
                0 => this.save(false, window, cx, move |this, saved, window, cx| {
                    if saved {
                        this.start_html_export(part, window, cx);
                    }
                }),
                1 => this.start_html_export(part, window, cx),
                _ => {}
            },
        );
    }

    /// 在背景把整棵樹（`part` 有值時是選取項目的範圍，含節點文件）轉成單一網頁檔，轉好再開另存對話框。
    fn start_html_export(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const TITLE: &str = "匯出網頁";
        let (sub, selected) = match part {
            Some(nodes) => {
                let (sub, ids) = self.map.part(&nodes);
                let selected = self.map.selection().and_then(|s| ids.get(&s).copied());
                (Some(sub), selected)
            }
            None => (None, self.map.selection()),
        };
        let map = sub.as_ref().unwrap_or(&self.map);
        let tree = map.doc.tree().clone();
        let expanded = tree
            .descendants(ROOT)
            .into_iter()
            .filter(|&n| map.is_expanded(n))
            .collect();
        let title = Path::new(&self.default_target("html").0)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let job = HtmlJob {
            title,
            tree,
            expanded,
            selected,
            docs_dir: self.docs_dir(),
            with_docs: map.docs.clone(),
        };
        let task = cx.background_spawn(async move { html_export::build(&job) });
        cx.spawn_in(window, async move |this, cx| {
            let html = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.save_bytes(
                    TITLE,
                    "網頁",
                    &["html", "htm"],
                    html.into_bytes(),
                    window,
                    cx,
                )
            });
        })
        .detach();
    }

    /// 另存對話框（預設檔名與資料夾見 §10.5），寫入失敗跳警告。
    fn save_bytes(
        &mut self,
        title: &'static str,
        filter: &'static str,
        exts: &'static [&'static str],
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, dir) = self.default_target(exts[0]);
        cx.spawn_in(window, async move |this, cx| {
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_title(title)
                .add_filter(filter, exts)
                .set_file_name(name);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            if let Some(path) = dialog.save_file().await.map(|h| h.path().to_path_buf()) {
                let result = docs::write_atomic(&path, &bytes);
                let _ = this.update_in(cx, |this, window, cx| {
                    this.export_saved(title, result, window, cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn render_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let overlay = self.overlay.as_ref()?;
        let button = |id: &'static str, label: &'static str| dialog_button(id, label, true);
        let close = |cx: &mut Context<Self>| {
            button("overlay-close", "關閉")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.overlay = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let (title, body, mut left, buttons): DialogParts = match overlay {
            Overlay::Import(kind, input) => (
                kind.title().to_string(),
                div()
                    .flex_1()
                    .p(px(6.))
                    .border_1()
                    .border_color(rgb(0xa0a0a0))
                    .font_family(super::FONT_FAMILY)
                    .text_size(px(super::FONT_PX))
                    .child(Textarea::new(input))
                    .into_any_element(),
                Vec::new(),
                vec![
                    button("import-ok", "匯入")
                        .on_click(cx.listener(|this, _, window, cx| this.do_import(window, cx)))
                        .into_any_element(),
                    button("import-cancel", "取消")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.overlay = None;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                ],
            ),
            Overlay::Text {
                kind,
                text,
                input,
                markdown,
            } => {
                let job = markdown.as_ref().map(|m| m.job.clone());
                let frame = div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(rgb(0xa0a0a0));
                let body = match markdown {
                    Some(m) if !m.source => frame
                        .p(px(8.))
                        .text_size(px(15.))
                        .line_height(relative(1.6))
                        .child(markdown_export::preview(&m.view)),
                    _ => frame
                        .p(px(4.))
                        .font_family(super::FONT_FAMILY)
                        .text_size(px(super::FONT_PX))
                        .line_height(px(super::FONT_PX * 1.3))
                        .child(Textarea::new(input)),
                };
                let mode = markdown.as_ref().map(|m| {
                    button("text-mode", if m.source { "預覽" } else { "原始碼" })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_markdown_source(window, cx)
                        }))
                        .into_any_element()
                });
                let (kind, copy_text, save_text) = (*kind, text.clone(), text.clone());
                (
                    kind.title().to_string(),
                    body.into_any_element(),
                    mode.into_iter().collect(),
                    vec![
                        button("text-copy", "複製")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_export(copy_text.to_string(), cx)
                            }))
                            .into_any_element(),
                        button("text-save", "儲存...")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let (text, job) = (save_text.clone(), job.clone());
                                this.save_text(
                                    kind.title(),
                                    kind.filters(),
                                    // Markdown 不加 BOM：有些工具會因此認不得第一行的標題。
                                    move |path| match job {
                                        Some(job) => job.text(Some(path)).into_bytes(),
                                        None => with_bom(&text),
                                    },
                                    window,
                                    cx,
                                )
                            }))
                            .into_any_element(),
                        close(cx),
                    ],
                )
            }
            Overlay::Table(t) => {
                let total: f32 = t.widths.iter().sum();
                let (rows, widths) = (t.rows.clone(), t.widths.clone());
                let list = uniform_list(
                    "table-rows",
                    rows.len() - 1,
                    move |range: std::ops::Range<usize>, _, _| {
                        range
                            .map(|i| table_row(&rows[i + 1], &widths, false))
                            .collect::<Vec<_>>()
                    },
                )
                .track_scroll(&t.down)
                .flex_1()
                .min_h_0();
                let copy = |id: &'static str, label: &'static str, delimiter: char| {
                    let rows = t.rows.clone();
                    button(id, label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy_export(csv::join(&rows, delimiter), cx)
                        }))
                        .into_any_element()
                };
                let save_rows = t.rows.clone();
                let down = TableDown {
                    across: t.across.clone(),
                    down: t.down.clone(),
                };
                (
                    TABLE_TITLE.to_string(),
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .border_1()
                        .border_color(rgb(0xa0a0a0))
                        .font_family(super::FONT_FAMILY)
                        .text_size(px(super::FONT_PX))
                        .child(
                            div()
                                .id("table-preview")
                                .size_full()
                                .overflow_x_scroll()
                                .restrict_scroll_to_axis()
                                .track_scroll(&t.across)
                                .child(
                                    div()
                                        .w(px(total + TABLE_SCROLLBAR_ROOM))
                                        .pb(px(TABLE_SCROLLBAR_ROOM))
                                        .min_w_full()
                                        .h_full()
                                        .flex()
                                        .flex_col()
                                        .child(table_row(&t.rows[0], &t.widths, true))
                                        .child(list),
                                ),
                        )
                        .child(Scrollbar::vertical(&down).mode(ScrollbarMode::Always))
                        .child(Scrollbar::horizontal(&t.across).mode(ScrollbarMode::Always))
                        .into_any_element(),
                    Vec::new(),
                    vec![
                        copy("table-copy-csv", "複製(csv)", ','),
                        copy("table-copy-tab", "複製(tab)", '\t'),
                        button("table-save", "儲存...")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let rows = save_rows.clone();
                                this.save_text(
                                    TABLE_TITLE,
                                    &[
                                        ("CSV (逗號分隔)", &["csv"]),
                                        ("文字檔 (Tab 字元分隔)", &["txt"]),
                                    ],
                                    move |path| with_bom(&csv::join(&rows, table_delimiter(path))),
                                    window,
                                    cx,
                                )
                            }))
                            .into_any_element(),
                        close(cx),
                    ],
                )
            }
            Overlay::Image { png, image, scroll } => {
                let (copy_png, save_png) = (png.clone(), png.clone());
                (
                    "匯出圖片".to_string(),
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .border_1()
                        .border_color(rgb(0xa0a0a0))
                        .bg(rgb(0xe8e8e8))
                        .child(
                            div()
                                .id("image-preview")
                                .size_full()
                                .overflow_scroll()
                                .track_scroll(scroll)
                                .child(
                                    img(image.clone())
                                        .flex_none()
                                        .w(px(png.width as f32 / png.pixel_scale))
                                        .h(px(png.height as f32 / png.pixel_scale)),
                                ),
                        )
                        .child(Scrollbar::new(scroll).mode(ScrollbarMode::Always))
                        .into_any_element(),
                    Vec::new(),
                    vec![
                        button("image-copy", "複製")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                match image::copy_to_clipboard(&copy_png) {
                                    Ok(()) => this.show_notice(COPIED, cx),
                                    Err(msg) => {
                                        this.alert("匯出圖片", &msg, window, cx, |_, _, _| {})
                                    }
                                }
                            }))
                            .into_any_element(),
                        button("image-save", "儲存...")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_png(save_png.clone(), "匯出圖片", window, cx)
                            }))
                            .into_any_element(),
                        close(cx),
                    ],
                )
            }
            Overlay::Doc(d) => self.render_doc(d, cx),
        };
        // 文件要讀，視窗越大給越多空間；其他視窗維持固定大小。
        let doc = matches!(
            overlay,
            Overlay::Doc(_)
                | Overlay::Text {
                    markdown: Some(_),
                    ..
                }
        );
        left.extend(self.render_notice());
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000040))
                .occlude()
                .child(
                    div()
                        .w(px(600.))
                        .h(px(420.))
                        .when(doc, |d| d.w(relative(0.9)).max_w(px(960.)).h(relative(0.9)))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(12.))
                        .bg(white())
                        .border_1()
                        .border_color(rgb(0x808080))
                        .shadow_lg()
                        .child(div().text_size(px(14.)).truncate().child(title))
                        .child(body)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(8.))
                                .children(left)
                                .child(div().flex_1())
                                .children(buttons),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.overlay.take().is_some() {
            // 從搜尋結果清單開啟的預覽，關掉後回到清單。
            let list = self.search.as_mut().and_then(|s| {
                let back = std::mem::take(&mut s.list.back);
                (back && s.list.open).then_some(&s.list)
            });
            let focus = list.map_or(&self.focus, |l| &l.focus);
            window.focus(focus, cx);
            cx.notify();
            return true;
        }
        false
    }
}

/// 視窗下方的按鈕；不能按時變灰。
pub(super) fn dialog_button(id: &'static str, label: &'static str, enabled: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px(px(14.))
        .py(px(4.))
        .border_1()
        .rounded(px(3.))
        .bg(rgb(0xf0f0f0))
        .child(label);
    if enabled {
        base.border_color(rgb(0xa0a0a0))
            .hover(|s| s.bg(rgb(0xe0e8f4)))
            .cursor_pointer()
    } else {
        base.border_color(rgb(0xd0d0d0)).text_color(rgb(0xa0a0a0))
    }
}

#[cfg(test)]
mod tests {
    use super::table_delimiter;
    use std::path::Path;

    #[test]
    fn table_delimiter_follows_extension() {
        assert_eq!(table_delimiter(Path::new("a.csv")), ',');
        assert_eq!(table_delimiter(Path::new("a.b.TXT")), '\t');
        assert_eq!(table_delimiter(Path::new("txt")), ',');
    }
}
