//! 尋找與取代在心智圖這一側的狀態與動作（§8.8）；視窗在 `find_window.rs`。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::*;
use regex::Regex;

use super::find_history::History;
use super::find_window::{self, FindWindow, Mode, Place};
use super::owned_window::bring_to_front;
use super::search_list::SearchList;
use super::{MapView, paint};
use crate::docs;
use crate::search::{self, Hits, Options};
use crate::tree::{NodeId, Uid};

/// 搜尋到的文字，與目前這一個。
pub const FOUND_COLOR: (u8, u8, u8) = (255, 235, 59);
const FOUND_CURRENT: (u8, u8, u8) = (255, 150, 50);

pub fn hit_color(current: bool) -> Hsla {
    paint::color(if current { FOUND_CURRENT } else { FOUND_COLOR })
}

pub struct Finder {
    /// 視窗開著。關掉後留著文字與選項，下次開啟時沿用。
    open: bool,
    window: Option<(AnyWindowHandle, WeakEntity<FindWindow>)>,
    /// 上次關閉時的位置。
    place: Option<Place>,
    query: String,
    replacement: String,
    history: History,
    /// 向上尋找。
    up: bool,
    options: Options,
    pattern: Option<Regex>,
    error: Option<String>,
    /// 取代的結果。
    note: Option<String>,
    pub(super) hits: Rc<Hits>,
    /// 讀進來的節點文件；None 表示還沒讀，或檔案可能改過了要重讀。
    docs: Option<HashMap<Uid, String>>,
    pub(super) list: SearchList,
}

impl Finder {
    /// 視窗或結果清單開著時才搜尋與上色。
    fn is_active(&self) -> bool {
        self.open || self.list.open
    }
}

/// 視窗要顯示的狀態。
pub struct Status {
    pub count: String,
    pub note: String,
    pub is_error: bool,
    pub total: usize,
    /// 有搜尋文字而且沒有寫錯。
    pub valid: bool,
    /// 主視窗正顯示對話框，不能動後面的心智圖。
    pub blocked: bool,
    /// 依視窗上的順序，見 [`MapView::toggle_search_option`]。
    pub options: [bool; 4],
}

/// 畫節點時要上色的範圍。
pub struct SearchPaint {
    pub hits: Rc<Hits>,
    pub names: HashMap<NodeId, String>,
    /// 選取的節點就是目前這一個結果。
    pub current: Option<NodeId>,
}

impl SearchPaint {
    /// 方塊每一行要上色的範圍；第二個值是「目前這一個」。
    pub fn of(&self, node: NodeId, lines: &[String]) -> Option<(Vec<Vec<Range<usize>>>, bool)> {
        let ranges = self.hits.ranges.get(&node)?;
        let name = self.names.get(&node)?;
        Some((
            search::line_ranges(name, lines, ranges),
            self.current == Some(node),
        ))
    }
}

impl SearchPaint {
    /// 文件內容符合時，文件圖示的底色。
    pub fn doc_icon(&self, node: NodeId) -> Option<Hsla> {
        self.hits
            .docs
            .contains_key(&node)
            .then(|| hit_color(self.current == Some(node)))
    }
}

impl MapView {
    pub(super) fn open_search(&self) -> Option<&Finder> {
        self.search.as_ref().filter(|s| s.is_active())
    }

    /// `Ctrl+F`、`Ctrl+H`：開啟視窗；已經開著就切換過去。
    pub(super) fn show_search(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_edit(false, window, cx);
        let s = self.search.get_or_insert_with(|| Finder {
            open: false,
            window: None,
            place: None,
            query: String::new(),
            replacement: String::new(),
            history: History::default(),
            up: false,
            options: Options::default(),
            pattern: None,
            error: None,
            note: None,
            hits: Rc::default(),
            docs: None,
            list: SearchList::new(cx),
        });
        s.open = true;
        let opened = s.window.clone().is_some_and(|(handle, view)| {
            handle
                .update(cx, |_, window, cx| {
                    let _ = view.update(cx, |v, cx| v.enter(mode, window, cx));
                    bring_to_front(window, cx);
                })
                .is_ok()
        });
        if !opened {
            let (map, main) = (cx.entity(), window.window_handle());
            cx.defer(move |cx| find_window::open(map, main, mode, cx));
        }
        self.refresh_search();
        cx.notify();
    }

    pub(super) fn search_opened(
        &mut self,
        opened: Option<(AnyWindowHandle, WeakEntity<FindWindow>)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = &mut self.search {
            s.open = opened.is_some();
            s.window = opened;
        }
        cx.notify();
    }

    /// 視窗關掉了；結果清單開著時留著，繼續上色。
    pub(super) fn search_closed(&mut self, place: Place, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            s.open = false;
            s.window = None;
            s.place = Some(place);
            // 重開時不再顯示上一次取代的結果。
            s.note = None;
        }
        cx.notify();
    }

    pub(super) fn search_place(&self) -> Option<Place> {
        self.search.as_ref()?.place
    }

    pub(super) fn search_texts(&self) -> (String, String) {
        self.search
            .as_ref()
            .map(|s| (s.query.clone(), s.replacement.clone()))
            .unwrap_or_default()
    }

    /// 切到開著的視窗；沒開就回傳 false。
    pub(super) fn focus_find_window(&self, cx: &mut Context<Self>) -> bool {
        let handle = self
            .search
            .as_ref()
            .and_then(|s| Some(s.window.as_ref()?.0));
        handle.is_some_and(|h| {
            h.update(cx, |_, window, cx| bring_to_front(window, cx))
                .is_ok()
        })
    }

    /// 在畫布按 Esc：先關結果清單，再關視窗。
    pub(super) fn escape_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.close_search_list(window, cx) || self.close_find_window(cx)
    }

    /// 關閉視窗；沒開就回傳 false。
    pub(super) fn close_find_window(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((handle, _)) = self.search.as_mut().and_then(|s| s.window.take()) else {
            return false;
        };
        let place = handle.update(cx, |_, window, cx| {
            window.remove_window();
            find_window::place_of(window, cx)
        });
        if let Ok(place) = place {
            self.search_closed(place, cx);
        }
        true
    }

    pub(super) fn find_history(&mut self) -> Option<&mut History> {
        self.search.as_mut().map(|s| &mut s.history)
    }

    pub(super) fn clear_search_note(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            s.note = None;
        }
        cx.notify();
    }

    pub(super) fn set_search_texts(
        &mut self,
        query: String,
        replacement: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = &mut self.search {
            s.query = query;
            s.replacement = replacement;
        }
        self.compile_search(cx);
    }

    /// 依視窗上的順序：向上尋找、包含文件內容、區分大小寫、規則運算式。
    pub(super) fn toggle_search_option(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            let o = &mut s.options;
            let flags = [&mut s.up, &mut o.docs, &mut o.case, &mut o.regex];
            if let Some(flag) = flags.into_iter().nth(i) {
                *flag = !*flag;
            }
        }
        self.compile_search(cx);
    }

    /// 文字或選項改變：只重新比對，不動選取與展開狀態。
    fn compile_search(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search {
            s.note = None;
            (s.pattern, s.error) = match search::compile(&s.query, s.options) {
                Ok(p) => (p, None),
                Err(e) => (None, Some(e)),
            };
        }
        self.refresh_search();
        cx.notify();
    }

    /// 節點文件可能改過了：下次比對時重讀。
    pub(super) fn forget_search_docs(&mut self) {
        if let Some(s) = &mut self.search {
            s.docs = None;
        }
    }

    /// 搜尋中而且要找文件內容時的搜尋條件（預覽文件時上色用）。
    pub(super) fn search_doc_pattern(&self) -> Option<Regex> {
        let s = self.open_search().filter(|s| s.options.docs)?;
        s.pattern.clone()
    }

    /// 重新比對；樹或待辦篩選改變後也要呼叫。
    pub(super) fn refresh_search(&mut self) {
        let dir = self.docs_dir();
        let Some(s) = self.search.as_mut().filter(|s| s.is_active()) else {
            return;
        };
        let none = HashMap::new();
        let texts = if s.options.docs && s.pattern.is_some() {
            // 讀不到的文件略過。
            &*s.docs
                .get_or_insert_with(|| read_docs(dir.as_deref(), &self.map.docs))
        } else {
            &none
        };
        let tree = self.map.doc.tree();
        s.hits = Rc::new(match &s.pattern {
            Some(re) => search::search(tree, re, &self.map.task_filter.hidden(tree), texts),
            None => Hits::default(),
        });
    }

    /// 選取下一個（或上一個）結果，展開路徑並捲到看得見的地方。
    pub(super) fn search_step(
        &mut self,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.is_some() {
            return;
        }
        self.commit_edit(false, window, cx);
        if let Some(s) = &mut self.search {
            s.note = None;
        }
        self.step_to_hit(reverse, window, cx);
    }

    /// 依「向上尋找」決定方向；`reverse` 是反過來。
    fn step_to_hit(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.open_search().and_then(|s| {
            s.hits
                .step(self.map.doc.tree(), self.map.selection(), s.up == reverse)
        });
        if let Some(n) = next {
            self.map.click_node(n);
            self.after_select(window, cx);
            self.scroll_list_to_current();
        }
    }

    /// 取代的對象：全部結果，或只有目前這一個（選取的節點不是結果時沒有）。
    fn replace_targets(&self, all: bool) -> Vec<NodeId> {
        let Some(s) = self.open_search() else {
            return Vec::new();
        };
        let selected = self.map.selection();
        s.hits
            .nodes
            .iter()
            .copied()
            .filter(|&n| all || Some(n) == selected)
            .collect()
    }

    /// 取代會改寫幾份文件；重讀檔案再算。
    pub(super) fn docs_to_replace(&mut self, all: bool) -> usize {
        self.forget_search_docs();
        self.refresh_search();
        let targets = self.replace_targets(all);
        self.open_search().map_or(0, |s| {
            targets
                .iter()
                .filter(|n| s.hits.docs.contains_key(n))
                .count()
        })
    }

    /// 取代目前這一個節點裡所有符合的文字，再跳到下一個；`all` 是全部結果一次取代。
    /// 選取的節點不是結果時，「取代」只跳到下一個。
    pub(super) fn search_replace(
        &mut self,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.is_some() {
            return;
        }
        self.commit_edit(false, window, cx);
        let targets = self.replace_targets(all);
        if targets.is_empty() {
            self.step_to_hit(false, window, cx);
            return;
        }
        let dir = self.docs_dir();
        let Some(s) = self.open_search() else {
            return;
        };
        let Some(re) = s.pattern.clone() else {
            return;
        };
        let (with, regex) = (s.replacement.clone(), s.options.regex);
        let tree = self.map.doc.tree();
        let names: Vec<(NodeId, String)> = targets
            .iter()
            .filter(|n| s.hits.ranges.contains_key(n))
            .map(|&n| (n, search::replace(&re, tree.name(n), &with, regex)))
            .collect();
        let (mut docs_done, mut docs_failed) = (0, 0);
        for uid in targets
            .iter()
            .filter(|n| s.hits.docs.contains_key(n))
            .filter_map(|&n| tree.uid(n))
        {
            match dir
                .as_deref()
                .ok_or(())
                .and_then(|d| replace_in_doc(d, uid, &re, &with, regex))
            {
                Ok(()) => docs_done += 1,
                Err(()) => docs_failed += 1,
            }
        }
        let count = names.len();
        let (edit, invalid) = self.map.doc.rename_many(&names);
        self.forget_search_docs();
        self.after_edit(edit, window, cx);
        if !all {
            self.step_to_hit(false, window, cx);
        }
        let mut done = Vec::new();
        if count > invalid || docs_done == 0 {
            done.push(format!("{} 個節點名稱", count - invalid));
        }
        if docs_done > 0 {
            done.push(format!("{docs_done} 份文件"));
        }
        let mut note = format!("已取代 {}", done.join("、"));
        if invalid > 0 {
            note += &format!("；{invalid} 個名稱會變成空白或含有「|」，沒有取代");
        }
        if docs_failed > 0 {
            note += &format!("；{docs_failed} 份文件無法改寫");
        }
        if let Some(s) = &mut self.search {
            s.note = Some(note);
        }
        cx.notify();
    }

    pub(super) fn search_status(&self) -> Status {
        let blocked = self.overlay.is_some();
        let Some(s) = &self.search else {
            return Status {
                count: String::new(),
                note: String::new(),
                is_error: false,
                total: 0,
                valid: false,
                blocked,
                options: [false; 4],
            };
        };
        let total = s.hits.nodes.len();
        let at = self
            .map
            .selection()
            .and_then(|n| s.hits.nodes.iter().position(|&h| h == n));
        let count = match (&s.pattern, at) {
            (None, _) => String::new(),
            (_, Some(i)) => format!("符合條件項目：{} / {total} 個", i + 1),
            (_, None) => format!("符合條件項目：{total} 個"),
        };
        let note = match (&s.error, &s.note) {
            (Some(e), _) => format!("運算式有誤：{e}"),
            (_, Some(note)) => note.clone(),
            _ if s.hits.hidden > 0 => format!("另有 {} 個被待辦篩選藏起來", s.hits.hidden),
            _ => String::new(),
        };
        Status {
            count,
            note,
            is_error: s.error.is_some(),
            total,
            valid: s.pattern.is_some(),
            blocked,
            options: [s.up, s.options.docs, s.options.case, s.options.regex],
        }
    }

    pub(super) fn search_paint(&self) -> Option<SearchPaint> {
        let s = self.open_search().filter(|s| !s.hits.nodes.is_empty())?;
        let tree = self.map.doc.tree();
        // 只有畫在圖上的節點用得到名稱。
        let names = self
            .map
            .layout
            .index
            .keys()
            .filter(|n| s.hits.ranges.contains_key(n))
            .map(|&n| (n, tree.name(n).to_string()))
            .collect();
        Some(SearchPaint {
            hits: s.hits.clone(),
            names,
            current: self.map.selection(),
        })
    }
}

fn read_docs(dir: Option<&std::path::Path>, uids: &HashSet<Uid>) -> HashMap<Uid, String> {
    let Some(dir) = dir else {
        return HashMap::new();
    };
    uids.iter()
        .filter_map(|&u| Some((u, docs::read_doc(dir, u).ok()?.text)))
        .collect()
}

/// 改寫一份節點文件，沿用原檔的換行與 BOM。不是 UTF-8 的檔案不寫，免得毀掉內容。
fn replace_in_doc(
    dir: &std::path::Path,
    uid: Uid,
    re: &Regex,
    with: &str,
    regex: bool,
) -> Result<(), ()> {
    let doc = docs::read_doc(dir, uid).map_err(|_| ())?;
    if !doc.utf8 {
        return Err(());
    }
    let text = search::replace_doc(re, &doc.text, with, regex);
    if text != doc.text {
        docs::write_doc(dir, uid, &doc.encode(&text)).map_err(|_| ())?;
    }
    Ok(())
}
