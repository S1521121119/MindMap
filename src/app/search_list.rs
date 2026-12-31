//! 「全部尋找」的結果清單（§8.8）：畫布下方，上緣可以拖曳調整高度。

use std::ops::Range;

use gpui_kit::base::{Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::finder::{FOUND_COLOR, hit_color};
use super::owned_window::bring_to_front;
use super::{Gesture, MENU_BAR_H, MapView, STATUS_BAR_H, paint};
use crate::search::Row;

const ROW_H: f32 = 22.0;
const TITLE_H: f32 = 26.0;
/// 拖曳調整高度的感應區。
const GRIP_H: f32 = 6.0;
const MIN_H: f32 = TITLE_H + 2.0 * ROW_H;
/// 清單拉到最高時，畫布至少留下的高度。
const MIN_CANVAS_H: f32 = 140.0;

pub struct SearchList {
    pub open: bool,
    pub focus: FocusHandle,
    /// 使用者拖出來的高度；沒拖過就是畫布的三分之一。
    height: Option<f32>,
    /// 最後停留的結果。選取的節點換了就不算數，見 [`MapView::current_row`]。
    row: Option<usize>,
    scroll: UniformListScrollHandle,
    /// 從清單開啟文件預覽：關掉預覽後焦點回到清單。
    pub back: bool,
}

impl SearchList {
    pub fn new(cx: &mut App) -> Self {
        SearchList {
            open: false,
            focus: cx.focus_handle(),
            height: None,
            row: None,
            scroll: UniformListScrollHandle::new(),
            back: false,
        }
    }
}

/// 文字加上搜尋的底色。
fn marked(text: String, ranges: &[Range<usize>], back: Hsla) -> StyledText {
    let style = HighlightStyle {
        background_color: Some(back),
        ..HighlightStyle::default()
    };
    StyledText::new(text).with_highlights(ranges.iter().map(|r| (r.clone(), style)))
}

impl MapView {
    /// 目前停在哪一筆：選取的節點有好幾筆時是最後停留的那一筆，否則是它的第一筆。
    fn current_row(&self) -> Option<usize> {
        let s = self.open_search()?;
        let selected = self.map.selection()?;
        let rows = &s.hits.rows;
        s.list
            .row
            .filter(|&i| rows.get(i).is_some_and(|r| r.node == selected))
            .or_else(|| rows.iter().position(|r| r.node == selected))
    }

    pub(super) fn search_list_has_focus(&self, window: &Window) -> bool {
        self.open_search()
            .is_some_and(|s| s.list.open && s.list.focus.is_focused(window))
    }

    /// 開啟清單並把焦點移過去；不改變選取。
    pub(super) fn show_search_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            s.list.open = true;
            window.focus(&s.list.focus, cx);
        }
        bring_to_front(window, cx);
        self.scroll_list_to_current();
        cx.notify();
    }

    /// 關閉清單，回到尋找視窗；視窗沒開就回到畫布。
    pub(super) fn close_search_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(s) = self.search.as_mut().filter(|s| s.list.open) else {
            return false;
        };
        s.list.open = false;
        window.focus(&self.focus, cx);
        self.focus_find_window(cx);
        cx.notify();
        true
    }

    pub(super) fn scroll_list_to_current(&self) {
        if let (Some(i), Some(s)) = (self.current_row(), self.open_search()) {
            s.list.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    /// 畫布跳到第 `i` 筆的節點，焦點不變。
    fn go_to_row(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let Some(node) = s.hits.rows.get(i).map(|r| r.node) else {
            return;
        };
        s.list.row = Some(i);
        self.map.click_node(node);
        self.after_select(window, cx);
        self.scroll_list_to_current();
    }

    /// 雙擊或 Enter：節點名稱回到畫布操作，文件內容開啟預覽並捲到那一處。
    fn open_row(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_row(i, window, cx);
        let Some(s) = self.search.as_mut() else {
            return;
        };
        let Some(&Row { node, doc }) = s.hits.rows.get(i) else {
            return;
        };
        match doc.and_then(|d| s.hits.docs.get(&node)?.get(d)) {
            Some(hit) => {
                let first = hit.first;
                self.preview_doc_at(node, first, window, cx);
                if self.overlay.is_some()
                    && let Some(s) = &mut self.search
                {
                    s.list.back = true;
                }
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// 清單有焦點時的按鍵；回傳 true 表示處理了。
    pub(super) fn search_list_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(last) = self
            .open_search()
            .and_then(|s| s.hits.rows.len().checked_sub(1))
        else {
            return false;
        };
        let at = self.current_row();
        let page = ((self.list_height(window) - TITLE_H) / ROW_H).max(1.0) as usize;
        let to = match key {
            "down" => at.map_or(0, |i| i + 1),
            "up" => at.map_or(last, |i| i.saturating_sub(1)),
            "pagedown" => at.map_or(0, |i| i + page),
            "pageup" => at.map_or(0, |i| i.saturating_sub(page)),
            "home" => 0,
            "end" => last,
            "enter" => {
                if let Some(i) = at {
                    self.open_row(i, window, cx);
                }
                return true;
            }
            _ => return false,
        };
        self.go_to_row(to.min(last), window, cx);
        true
    }

    fn list_height(&self, window: &Window) -> f32 {
        let room = f32::from(window.viewport_size().height) - MENU_BAR_H - STATUS_BAR_H;
        let height = self.open_search().and_then(|s| s.list.height);
        height
            .unwrap_or(room / 3.0)
            .min(room - MIN_CANVAS_H)
            .max(MIN_H)
    }

    /// 拖曳清單上緣：`start` 是按下時的游標高度與清單高度。
    pub(super) fn resize_list(&mut self, start: (f32, f32), y: f32) {
        if let Some(s) = &mut self.search {
            s.list.height = Some((start.1 + start.0 - y).max(MIN_H));
        }
    }

    fn render_row(
        &self,
        i: usize,
        current: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hits = &self.open_search()?.hits;
        let &Row { node, doc } = hits.rows.get(i)?;
        let tree = self.map.doc.tree();
        // 結果還沒跟上樹的改變時不畫。
        if !tree.contains(node) {
            return None;
        }
        let is_current = current == Some(i);
        let back = hit_color(is_current);
        let gray = rgb(0x707070);
        let row = div()
            .id(("search-row", i))
            .w_full()
            .h(px(ROW_H))
            .pl(px(8.))
            .pr(px(20.))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_pointer()
            .map(|d| {
                if is_current {
                    d.bg(rgb(0xcce4f7))
                } else {
                    d.hover(|d| d.bg(rgb(0xeaf3fb)))
                }
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.click_count() >= 2 {
                    this.open_row(i, window, cx);
                } else {
                    this.go_to_row(i, window, cx);
                }
            }));
        let row = match doc {
            None => {
                let mut path: Vec<String> = tree
                    .path_names(node)
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                let name = path.pop().unwrap_or_default();
                let ranges = hits.ranges.get(&node).map_or(&[][..], |r| r);
                // 放不下時先截短前面的路徑，名稱盡量完整。
                row.when(!path.is_empty(), |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(gray)
                            .child(path.join(" > ")),
                    )
                    .child(div().flex_none().px(px(4.)).text_color(gray).child(">"))
                })
                .child(
                    div()
                        .flex_none()
                        .max_w(relative(0.75))
                        .truncate()
                        .child(marked(name, ranges, back)),
                )
            }
            Some(d) => {
                let hit = hits.docs.get(&node)?.get(d)?;
                // 只有文件符合的節點沒有名稱那一列，所以第一筆要寫出是哪個節點。
                let owner = (d == 0 && !hits.ranges.contains_key(&node))
                    .then(|| tree.path_names(node).join(" > "));
                row.when_some(owner, |r, owner| {
                    r.child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.4))
                            .truncate()
                            .text_color(gray)
                            .child(owner),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .text_color(rgb(0x0563c1))
                        .child(format!("文件第 {} 行", hit.line)),
                )
                .child(div().flex_1().min_w_0().truncate().child(marked(
                    hit.text.clone(),
                    &hit.ranges,
                    back,
                )))
            }
        };
        Some(row.into_any_element())
    }

    pub(super) fn render_search_list(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = self.open_search().filter(|s| s.list.open)?;
        let height = self.list_height(window);
        let count = s.hits.rows.len();
        let title = if count == 0 {
            "尋找結果：沒有符合的項目".to_string()
        } else {
            format!("尋找結果：{count} 筆，{} 個節點", s.hits.nodes.len())
        };
        let list = uniform_list(
            "search-rows",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| {
                let current = this.current_row();
                range
                    .map(|i| {
                        this.render_row(i, current, cx)
                            .unwrap_or_else(|| div().h(px(ROW_H)).into_any_element())
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&s.list.scroll)
        .size_full();
        let focused = s.list.focus.is_focused(window);
        Some(
            div()
                .relative()
                .flex_none()
                .w_full()
                .h(px(height))
                .flex()
                .flex_col()
                .bg(white())
                .border_t_1()
                .border_color(rgb(0xb0b0b0))
                .text_size(px(12.))
                .track_focus(&s.list.focus)
                .child(
                    div()
                        .flex_none()
                        .h(px(TITLE_H))
                        .pl(px(8.))
                        .pr(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .bg(if focused {
                            rgb(0xdcebf8)
                        } else {
                            rgb(0xf3f3f3)
                        })
                        .child(title)
                        .child(
                            div()
                                .id("search-list-close")
                                .px(px(6.))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(0xe0e0e0)))
                                .child("✕")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_search_list(window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(list)
                        .child(Scrollbar::vertical(&s.list.scroll).mode(ScrollbarMode::Always)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(-GRIP_H / 2.0))
                        .left_0()
                        .right_0()
                        .h(px(GRIP_H))
                        .occlude()
                        .cursor(CursorStyle::ResizeUpDown)
                        .hover(|d| d.bg(paint::color_a(paint::ACCENT, 0.5)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                                let start = (f32::from(e.position.y), height);
                                this.gesture = Gesture::ResizeList { start };
                            }),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// 預覽文件時的底色：依序是一般與目前這一處。
pub fn preview_colors() -> (Hsla, Hsla) {
    (paint::color(FOUND_COLOR), hit_color(true))
}
