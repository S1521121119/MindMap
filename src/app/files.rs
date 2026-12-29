//! 開檔、存檔、匯入、匯出與未存確認（§10.4～§10.8）。

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::input::{Textarea, TextareaState};
use gpui_kit::base::{Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::MapView;
use super::doc_window::{DialogParts, DocWindow};
use super::html_export::{self, HtmlJob};
use super::image::{self, Png};
use super::menu::Import;
use crate::docs;
use crate::document::{Document, UNTITLED};
use crate::formats::{Warnings, csv, native, outline, tree_text};
use crate::tree::{NodeId, ROOT, Tree};

/// 應用程式內的模態視窗。
pub enum Overlay {
    Import(Import, Entity<TextareaState>),
    /// 大綱、樹狀圖或表格的預覽：唯讀、可選取、可捲動。
    Text {
        kind: TextExport,
        text: SharedString,
        input: Entity<TextareaState>,
    },
    Image {
        png: Arc<Png>,
        image: Arc<Image>,
        scroll: ScrollHandle,
    },
    /// 節點文件的編輯與預覽（§10.9）。
    Doc(DocWindow),
}

#[derive(Clone, Copy, PartialEq)]
pub enum TextExport {
    Outline,
    Tree,
    Csv,
}

impl TextExport {
    fn title(self) -> &'static str {
        match self {
            TextExport::Outline => "匯出大綱",
            TextExport::Tree => "匯出樹狀圖",
            TextExport::Csv => "匯出表格",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            TextExport::Outline | TextExport::Tree => "txt",
            TextExport::Csv => "csv",
        }
    }
    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            TextExport::Outline | TextExport::Tree => ("文字檔", &["txt"]),
            TextExport::Csv => ("CSV", &["csv"]),
        }
    }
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

    /// 換上新的文件（§10.5「載入樹」）。
    pub(super) fn load_document(
        &mut self,
        doc: Document,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit = None;
        self.gesture = super::Gesture::None;
        self.map.replace_document(doc);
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
        let (doc, warnings) = if is_csv {
            let text = csv::decode(&bytes);
            let mut warnings = Warnings::default();
            if text.trim().is_empty() {
                warnings.push(format!("CSV 是空的：{}", path.display()));
            }
            let (tree, w) = csv::parse(&text, !text.trim().is_empty());
            warnings.extend(w);
            (
                Document::from_tree(tree, None, file_name(path), Some(path.to_path_buf())),
                warnings,
            )
        } else {
            match native::read(&String::from_utf8_lossy(&bytes)) {
                Ok((tree, w)) => (
                    Document::from_tree(tree, Some(path.to_path_buf()), file_name(path), None),
                    w,
                ),
                Err(msg) => {
                    self.alert("開啟", &msg, window, cx, |_, _, _| {});
                    return;
                }
            }
        };
        self.load_document(doc, window, cx);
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
        let text = native::write(self.map.doc.tree());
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
        cx.notify();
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
            this.load_document(doc, window, cx);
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
        match csv::write(&self.export_tree(part.as_deref())) {
            Ok(text) => self.open_text_preview(TextExport::Csv, text, window, cx),
            Err(msg) => self.alert(TextExport::Csv.title(), &msg, window, cx, |_, _, _| {}),
        }
    }

    pub(super) fn export_outline(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        let text = outline::write(&self.export_tree(part.as_deref()));
        self.open_text_preview(TextExport::Outline, text, window, cx);
    }

    pub(super) fn export_text(
        &mut self,
        part: Option<Vec<NodeId>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_edit(false, window, cx);
        let text = tree_text::write(&self.export_tree(part.as_deref()));
        self.open_text_preview(TextExport::Tree, text, window, cx);
    }

    fn open_text_preview(
        &mut self,
        kind: TextExport,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 預覽用 LF 顯示；儲存與複製用原本的 CRLF。
        let shown = text.replace("\r\n", "\n");
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).soft_wrap(false);
            state.set_editor_style(super::editor_style());
            state.set_scrollbar_renderer(Some(always_scrollbar()));
            state.set_value(shown, window, cx);
            state.set_readonly(true, cx);
            state
        });
        input.update(cx, |s, cx| s.focus(window, cx));
        self.overlay = Some(Overlay::Text {
            kind,
            text: text.into(),
            input,
        });
        cx.notify();
    }

    fn save_text(
        &mut self,
        kind: TextExport,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, dir) = self.default_target(kind.ext());
        let (filter_name, filter_ext) = kind.filter();
        cx.spawn_in(window, async move |this, cx| {
            let mut dialog = rfd::AsyncFileDialog::new()
                .set_title(kind.title())
                .add_filter(filter_name, filter_ext)
                .add_filter("所有檔案", &["*"])
                .set_file_name(name);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            if let Some(path) = dialog.save_file().await.map(|h| h.path().to_path_buf()) {
                let mut bytes = vec![0xEF, 0xBB, 0xBF];
                bytes.extend_from_slice(text.as_bytes());
                if let Err(msg) = docs::write_atomic(&path, &bytes) {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.alert(kind.title(), &msg, window, cx, |_, _, _| {})
                    });
                }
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
            if let Some(path) = dialog.save_file().await.map(|h| h.path().to_path_buf())
                && let Err(msg) = docs::write_atomic(&path, &bytes)
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.alert(title, &msg, window, cx, |_, _, _| {})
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
        let (title, body, left, buttons): DialogParts = match overlay {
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
            Overlay::Text { kind, text, input } => {
                let (kind, copy_text, save_text) = (*kind, text.clone(), text.clone());
                (
                    kind.title().to_string(),
                    div()
                        .flex_1()
                        .min_h_0()
                        .p(px(4.))
                        .border_1()
                        .border_color(rgb(0xa0a0a0))
                        .font_family(super::FONT_FAMILY)
                        .text_size(px(super::FONT_PX))
                        .line_height(px(super::FONT_PX * 1.3))
                        .child(Textarea::new(input))
                        .into_any_element(),
                    Vec::new(),
                    vec![
                        button("text-copy", "複製")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_text.to_string(),
                                ))
                            }))
                            .into_any_element(),
                        button("text-save", "儲存...")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_text(kind, save_text.clone(), window, cx)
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
                                if let Err(msg) = image::copy_to_clipboard(&copy_png) {
                                    this.alert("匯出圖片", &msg, window, cx, |_, _, _| {});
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
        let doc = matches!(overlay, Overlay::Doc(_));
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
            window.focus(&self.focus, cx);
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
