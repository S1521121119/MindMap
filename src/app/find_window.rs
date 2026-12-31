//! 尋找與取代的浮動視窗（§8.8）：主視窗的擁有視窗，一直在主視窗上面，兩邊都能操作。

use std::ops::Range;

use gpui_kit::base::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::find_history::Field;
use super::{MapView, ShiftTabKey, TabKey, editor_style, paint};

pub const CONTEXT: &str = "FindWindow";
pub const INPUT: &str = "FindWindow > Input";
actions!(find_window, [FindUp, FindDown]);

const WIDTH: f32 = 440.0;
const FIELD_H: f32 = 52.0;
const HEIGHT: f32 = 213.0;
/// 文字框在它那一欄裡的上緣（標籤的高度加間距）；按鈕對齊它。
const FIELD_TOP: f32 = 21.0;
const BUTTON_H: f32 = 25.0;
const BUTTON_GAP: f32 = 5.0;
/// 輸入框的下緣，歷史清單從這裡往下開。
const FIELD_BOTTOM: f32 = 54.0;
const ITEM_H: f32 = 22.0;

const OPTIONS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Find,
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Next,
    FindAll,
    Replace,
    ReplaceAll,
}

impl Mode {
    fn title(self) -> &'static str {
        match self {
            Mode::Find => "尋找文字",
            Mode::Replace => "取代文字",
        }
    }

    fn size(self) -> Size<Pixels> {
        let extra = if self == Mode::Replace { FIELD_H } else { 0.0 };
        size(px(WIDTH), px(HEIGHT + extra))
    }

    fn actions(self) -> &'static [Action] {
        match self {
            Mode::Find => &[Action::Next, Action::FindAll],
            Mode::Replace => &[Action::Next, Action::Replace, Action::ReplaceAll],
        }
    }
}

impl Action {
    /// 文字與便捷鍵。
    fn label(self) -> (&'static str, &'static str) {
        match self {
            Action::Next => ("找下一個", "N"),
            Action::FindAll => ("全部尋找", "F"),
            Action::Replace => ("取代", "R"),
            Action::ReplaceAll => ("全部取代", "A"),
        }
    }
}

/// 可以停留焦點的地方；按鈕的數字是 [`Mode::actions`] 裡的第幾個。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Field(Field),
    Option(usize),
    Button(usize),
}

impl Mode {
    /// Tab 的順序：每個文字框後面接著用到它的按鈕，選項排在最後。
    fn stops(self) -> Vec<Stop> {
        let buttons = |r: Range<usize>| r.map(Stop::Button);
        let count = self.actions().len();
        let mut stops = vec![Stop::Field(Field::Query)];
        match self {
            Mode::Find => stops.extend(buttons(0..count)),
            Mode::Replace => {
                stops.extend(buttons(0..1));
                stops.push(Stop::Field(Field::Replacement));
                stops.extend(buttons(1..count));
            }
        }
        stops.extend((0..OPTIONS).map(Stop::Option));
        stops
    }

    /// 停用的按鈕跳過；焦點所在的按鈕剛好停用時，照樣從它的位置往下走。
    fn tab(self, at: Option<Stop>, back: bool, enabled: impl Fn(Stop) -> bool) -> Stop {
        let stops = self.stops();
        let at = stops.iter().position(|&s| Some(s) == at);
        at.and_then(|at| next_enabled(&stops, at, back, enabled))
            .unwrap_or(stops[0])
    }

    /// 選項與按鈕各是一組，↑↓ 只在組內循環，也跳過停用的按鈕。
    fn arrow(self, at: Stop, up: bool, enabled: impl Fn(Stop) -> bool) -> Option<Stop> {
        let (group, i): (Vec<Stop>, usize) = match at {
            Stop::Field(_) => return None,
            Stop::Option(i) => ((0..OPTIONS).map(Stop::Option).collect(), i),
            Stop::Button(i) => ((0..self.actions().len()).map(Stop::Button).collect(), i),
        };
        next_enabled(&group, i, up, enabled)
    }
}

/// 從 `at` 往後（或往前）循環，第一個可以停的；其他的都停用時是 None。
fn next_enabled(
    stops: &[Stop],
    at: usize,
    back: bool,
    enabled: impl Fn(Stop) -> bool,
) -> Option<Stop> {
    let n = stops.len();
    (1..n)
        .map(|k| stops[(at + if back { n - k } else { k }) % n])
        .find(|&s| enabled(s))
}

/// 打開的歷史清單。
struct Dropdown {
    field: Field,
    items: Vec<String>,
    at: usize,
}

pub struct FindWindow {
    map: Entity<MapView>,
    main: AnyWindowHandle,
    mode: Mode,
    query: Entity<InputState>,
    replacement: Entity<InputState>,
    options: [FocusHandle; OPTIONS],
    buttons: [FocusHandle; 3],
    dropdown: Option<Dropdown>,
    /// 按「取代」會改到文件時只在第一次確認。
    docs_confirmed: bool,
    _subs: Vec<Subscription>,
}

/// 視窗的位置與所在的螢幕。
pub type Place = (Point<Pixels>, Option<DisplayId>);

/// 重開時要用的位置。`Window::bounds` 和開窗時指定的位置差一個標題列，不能用。
pub fn place_of(window: &Window, cx: &App) -> Place {
    let at = window.window_bounds().get_bounds().origin;
    (at, window.display(cx).map(|d| d.id()))
}

/// 開啟視窗。要在 `MapView` 的更新結束之後呼叫：第一次繪製就會讀它。
pub fn open(map: Entity<MapView>, main: AnyWindowHandle, mode: Mode, cx: &mut App) {
    let place = main.update(cx, |_, window, cx| (window.bounds(), window.display(cx)));
    let Ok((around, main_display)) = place else {
        return;
    };
    let size = mode.size();
    let last = map.read(cx).search_place();
    let origin = last.map_or(
        point(
            around.right() - size.width - px(24.),
            around.origin.y + px(64.),
        ),
        |(at, _)| at,
    );
    // 上次關在別的螢幕就開在那裡；那個螢幕不在了就跟著主視窗。
    let display = last
        .and_then(|(_, id)| cx.displays().into_iter().find(|d| Some(d.id()) == id))
        .or(main_display);
    let display_id = display.as_ref().map(|d| d.id());
    // 整個視窗都要在螢幕裡，否則 GPUI 會改用預設的位置與大小。
    let origin = display.map_or(origin, |d| {
        let screen = d.bounds();
        point(
            origin
                .x
                .min(screen.right() - size.width)
                .max(screen.origin.x),
            origin
                .y
                .min(screen.bottom() - size.height - px(40.))
                .max(screen.origin.y),
        )
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size })),
        titlebar: Some(TitlebarOptions {
            title: Some(mode.title().into()),
            ..Default::default()
        }),
        kind: WindowKind::Floating,
        is_resizable: false,
        is_minimizable: false,
        // 先設好擁有者再顯示，工作列才不會多一個按鈕。
        show: false,
        display_id,
        ..Default::default()
    };
    let owner = main
        .update(cx, |_, window, _| super::owned_window::hwnd(window))
        .ok()
        .flatten();
    let for_view = map.clone();
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        super::owned_window::set_owner(window, owner);
        cx.new(|cx| FindWindow::new(for_view, main, mode, window, cx))
    });
    let opened = opened.ok().map(|(handle, view)| {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        (handle, view.downgrade())
    });
    map.update(cx, |map, cx| map.search_opened(opened, cx));
}

impl FindWindow {
    fn new(
        map: Entity<MapView>,
        main: AnyWindowHandle,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (query, replacement) = map.read(cx).search_texts();
        let mut input = |text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).default_value(text);
                state.set_editor_style(editor_style());
                state
            })
        };
        let query = input(query, cx);
        let replacement = input(replacement, cx);
        let subs = vec![
            cx.subscribe(&query, Self::on_input),
            cx.subscribe(&replacement, Self::on_input),
            cx.observe(&map, |_, _, cx| cx.notify()),
        ];
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.closed(window, cx));
            true
        });
        query.update(cx, |q, cx| {
            q.focus(window, cx);
            q.select_all(window, cx);
        });
        FindWindow {
            map,
            main,
            mode,
            query,
            replacement,
            options: std::array::from_fn(|_| cx.focus_handle()),
            buttons: std::array::from_fn(|_| cx.focus_handle()),
            dropdown: None,
            docs_confirmed: false,
            _subs: subs,
        }
    }

    /// 切換成尋找或取代，焦點回到搜尋字串並全選。
    pub fn enter(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            window.set_window_title(mode.title());
            window.resize(mode.size());
            // 上一次取代的結果和新的模式無關。
            self.map.update(cx, |map, cx| map.clear_search_note(cx));
        }
        self.dropdown = None;
        self.query.update(cx, |q, cx| {
            q.focus(window, cx);
            q.select_all(window, cx);
        });
        cx.notify();
    }

    fn closed(&mut self, window: &Window, cx: &mut Context<Self>) {
        let place = place_of(window, cx);
        self.map.update(cx, |map, cx| map.search_closed(place, cx));
    }

    fn on_input(&mut self, _: Entity<InputState>, e: &InputEvent, cx: &mut Context<Self>) {
        if matches!(e, InputEvent::Change) {
            self.dropdown = None;
            self.sync_texts(cx);
        }
    }

    fn sync_texts(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_string();
        let replacement = self.replacement.read(cx).value().to_string();
        self.map
            .update(cx, |map, cx| map.set_search_texts(query, replacement, cx));
        cx.notify();
    }

    /// 對心智圖做事需要主視窗；等這個視窗的更新結束再做。
    fn on_map(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut MapView, &mut Window, &mut Context<MapView>) + 'static,
    ) {
        let (map, main) = (self.map.clone(), self.main);
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| map.update(cx, |m, cx| f(m, window, cx)));
        });
    }

    /// 跳到下一個結果；`reverse` 是和「向上尋找」相反的方向。
    fn step(&mut self, reverse: bool, cx: &mut Context<Self>) {
        self.dropdown = None;
        cx.notify();
        if self.enabled(Action::Next, cx) {
            self.remember(Field::Query, cx);
            self.on_map(cx, move |m, w, cx| m.search_step(reverse, w, cx));
        }
    }

    fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.dropdown = None;
        cx.notify();
        if !self.enabled(action, cx) {
            return;
        }
        self.remember(Field::Query, cx);
        match action {
            Action::Next => self.step(false, cx),
            Action::FindAll => self.on_map(cx, |m, w, cx| m.show_search_list(w, cx)),
            Action::Replace => self.replace(false, window, cx),
            Action::ReplaceAll => self.replace(true, window, cx),
        }
    }

    fn enabled(&self, action: Action, cx: &App) -> bool {
        let s = self.map.read(cx).search_status();
        !s.blocked && (s.total > 0 || action == Action::FindAll && s.valid)
    }

    fn replace(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(Field::Replacement, cx);
        let docs = self.map.update(cx, |map, _| map.docs_to_replace(all));
        if docs == 0 || !all && self.docs_confirmed {
            self.on_map(cx, move |m, w, cx| m.search_replace(all, w, cx));
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("這會直接改寫 {docs} 份節點文件，無法復原。"),
            Some("節點名稱的取代可以用 Ctrl+Z 復原，文件內容不行。要繼續嗎？"),
            &[
                PromptButton::Ok("取代".into()),
                PromptButton::Cancel("取消".into()),
            ],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.docs_confirmed |= !all;
                this.on_map(cx, move |m, w, cx| m.search_replace(all, w, cx));
            });
        })
        .detach();
    }

    // ---- 焦點與按鍵 ----

    fn input(&self, field: Field) -> &Entity<InputState> {
        match field {
            Field::Query => &self.query,
            Field::Replacement => &self.replacement,
        }
    }

    fn can_stop(&self, stop: Stop, cx: &App) -> bool {
        match stop {
            Stop::Button(i) => self.enabled(self.mode.actions()[i], cx),
            _ => true,
        }
    }

    fn focused(&self, window: &Window, cx: &App) -> Option<Stop> {
        self.mode.stops().into_iter().find(|&stop| match stop {
            Stop::Field(f) => self.input(f).read(cx).focus_handle(cx).is_focused(window),
            Stop::Option(i) => self.options[i].is_focused(window),
            Stop::Button(i) => self.buttons[i].is_focused(window),
        })
    }

    fn focus_stop(&mut self, stop: Stop, window: &mut Window, cx: &mut Context<Self>) {
        self.dropdown = None;
        match stop {
            Stop::Field(f) => self.input(f).update(cx, |f, cx| {
                f.focus(window, cx);
                f.select_all(window, cx);
            }),
            Stop::Option(i) => window.focus(&self.options[i], cx),
            Stop::Button(i) => window.focus(&self.buttons[i], cx),
        }
        cx.notify();
    }

    fn on_tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = self
            .mode
            .tab(self.focused(window, cx), back, |s| self.can_stop(s, cx));
        self.focus_stop(next, window, cx);
    }

    fn on_arrow(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.dropdown {
            let last = d.items.len() - 1;
            d.at = if up {
                d.at.saturating_sub(1)
            } else {
                (d.at + 1).min(last)
            };
            cx.notify();
            return;
        }
        match self.focused(window, cx) {
            // 文字框裡只有 ↓ 有作用：打開歷史清單。
            Some(Stop::Field(_)) if up => {}
            Some(Stop::Field(field)) => self.toggle_history(field, window, cx),
            Some(at) => {
                if let Some(next) = self.mode.arrow(at, up, |s| self.can_stop(s, cx)) {
                    self.focus_stop(next, window, cx);
                }
            }
            None => {}
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let at = self.focused(window, cx);
        let in_field = matches!(at, None | Some(Stop::Field(_)));
        match key {
            "escape" if !m.modified() => {
                if self.dropdown.take().is_none() {
                    self.closed(window, cx);
                    window.remove_window();
                }
            }
            "enter" if self.dropdown.is_some() => {
                let at = self.dropdown.as_ref().map_or(0, |d| d.at);
                self.pick_history(at, window, cx);
            }
            // 焦點在按鈕或選項上時，Enter 與空白鍵由 GPUI 當成按下它。
            "enter" if in_field && !m.control && !m.alt => {
                self.step(m.shift, cx);
            }
            "f" if m.control && !m.alt && !m.shift => self.enter(Mode::Find, window, cx),
            "h" if m.control && !m.alt && !m.shift => self.enter(Mode::Replace, window, cx),
            // 兩個文字框的便捷鍵都是 G，輪流切換。
            "g" if m.alt && !m.control => {
                let on_query = at == Some(Stop::Field(Field::Query));
                let next = if on_query && self.mode == Mode::Replace {
                    Field::Replacement
                } else {
                    Field::Query
                };
                self.focus_stop(Stop::Field(next), window, cx);
            }
            _ if m.alt && !m.control => {
                let hit = self
                    .mode
                    .actions()
                    .iter()
                    .find(|a| a.label().1.eq_ignore_ascii_case(key));
                match hit {
                    Some(&a) => self.run(a, window, cx),
                    None => return,
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ---- 歷史 ----

    fn remember(&self, field: Field, cx: &mut Context<Self>) {
        let text = self.input(field).read(cx).value();
        self.map.update(cx, |map, _| {
            if let Some(h) = map.find_history() {
                h.add(field, &text);
            }
        });
    }

    fn toggle_history(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.dropdown.take().map(|d| d.field);
        if was != Some(field) {
            self.focus_stop(Stop::Field(field), window, cx);
            let items = self.map.update(cx, |map, _| {
                map.find_history()
                    .map(|h| h.list(field).to_vec())
                    .unwrap_or_default()
            });
            if !items.is_empty() {
                self.dropdown = Some(Dropdown {
                    field,
                    items,
                    at: 0,
                });
            }
        }
        cx.notify();
    }

    fn pick_history(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.dropdown.take() else {
            return;
        };
        let Some(text) = d.items.into_iter().nth(i) else {
            return;
        };
        self.input(d.field).update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.sync_texts(cx);
    }

    // ---- 畫面 ----

    fn render_field(&self, field: Field, error: bool, cx: &mut Context<Self>) -> Div {
        let (label, input, clear_id, open_id) = match field {
            Field::Query => ("搜尋字串(", &self.query, "clear-find", "open-find"),
            Field::Replacement => (
                "取代為(",
                &self.replacement,
                "clear-replace",
                "open-replace",
            ),
        };
        div()
            .h(px(FIELD_H))
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(mnemonic(label, "G", "):"))
                    .child(
                        div()
                            .id(clear_id)
                            .text_color(rgb(0x0563c1))
                            .underline()
                            .cursor_pointer()
                            .child("清除歷史")
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.map.update(cx, |map, _| {
                                    if let Some(h) = map.find_history() {
                                        h.clear(field);
                                    }
                                });
                                this.dropdown = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .h(px(25.))
                    .flex()
                    .items_center()
                    .bg(white())
                    .border_1()
                    .border_color(if error { rgb(0xc42b1c) } else { rgb(0x8a8a8a) })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(5.))
                            .text_size(px(13.))
                            .child(Input::new(input)),
                    )
                    .child(
                        div()
                            .id(open_id)
                            .flex_none()
                            .w(px(20.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(9.))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(0xe0eefa)))
                            .child("▼")
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_history(field, window, cx)
                            })),
                    ),
            )
    }

    fn render_option(
        &self,
        i: usize,
        on: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = ["向上尋找", "包含文件內容", "區分大小寫", "規則運算式"][i];
        div()
            .id(("find-option", i))
            .track_focus(&self.options[i])
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(4.))
            .border_1()
            .border_color(rgba(0x00000000))
            .rounded(px(3.))
            .cursor_pointer()
            .when(self.options[i].is_focused(window), |d| {
                d.border_color(paint::color(paint::ACCENT))
                    .bg(rgb(0xe0eefa))
            })
            .child(
                div()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(white())
                    .border_1()
                    .rounded(px(2.))
                    .text_size(px(11.))
                    .border_color(rgb(0x626262))
                    .when(on, |d| {
                        d.bg(paint::color(paint::CHECK_ACCENT))
                            .text_color(white())
                            .child("✓")
                    }),
            )
            .child(label)
            // 用滑鼠點時不搶焦點，可以接著打字。
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.dropdown = None;
                this.map.update(cx, |m, cx| m.toggle_search_option(i, cx));
            }))
            .into_any_element()
    }

    fn render_button(
        &self,
        i: usize,
        action: Action,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = self.enabled(action, cx);
        let (label, key) = action.label();
        div()
            .id(("find-button", i))
            .track_focus(&self.buttons[i])
            .h(px(BUTTON_H))
            .flex()
            .items_center()
            .justify_center()
            .border_1()
            .rounded(px(3.))
            .bg(rgb(0xfdfdfd))
            .map(|d| {
                if enabled {
                    d.border_color(rgb(0xa0a0a0))
                        .hover(|s| s.bg(rgb(0xe0e8f4)))
                        .cursor_pointer()
                } else {
                    d.border_color(rgb(0xd0d0d0)).text_color(rgb(0xa0a0a0))
                }
            })
            .when(self.buttons[i].is_focused(window), |d| {
                d.border_color(paint::color(paint::ACCENT))
                    .bg(rgb(0xe0eefa))
            })
            // 「找下一個」對齊搜尋字串的文字框，「取代」對齊取代為的文字框。
            .when(action == Action::Next, |d| d.mt(px(FIELD_TOP)))
            .when(action == Action::Replace, |d| {
                d.mt(px(FIELD_H - BUTTON_H - BUTTON_GAP))
            })
            .child(mnemonic(label, key, ""))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, window, cx| this.run(action, window, cx)))
            .into_any_element()
    }

    fn render_history(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.dropdown.as_ref()?;
        let top = FIELD_BOTTOM
            + if d.field == Field::Replacement {
                FIELD_H
            } else {
                0.0
            };
        let room = f32::from(window.viewport_size().height) - top - 4.0;
        // 放不下時只顯示反白附近的幾筆。
        let rows = ((room / ITEM_H) as usize).clamp(1, d.items.len());
        let first = (d.at + 1).saturating_sub(rows);
        Some(
            div()
                .absolute()
                .top(px(top))
                .left(px(12.))
                .w(px(WIDTH - 12.0 - 12.0 - 12.0 - 120.0))
                .occlude()
                .bg(white())
                .border_1()
                .border_color(rgb(0x8a8a8a))
                .shadow_md()
                .children((first..first + rows).map(|i| {
                    div()
                        .id(("find-history", i))
                        .h(px(ITEM_H))
                        .px(px(5.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .map(|r| {
                            if i == d.at {
                                r.bg(rgb(0xcce4f7))
                            } else {
                                r.hover(|r| r.bg(rgb(0xeaf3fb)))
                            }
                        })
                        .child(div().min_w_0().truncate().child(d.items[i].clone()))
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.pick_history(i, window, cx)
                            }),
                        )
                }))
                .into_any_element(),
        )
    }
}

/// 便捷鍵加底線的文字。
fn mnemonic(label: &'static str, key: &'static str, tail: &'static str) -> Div {
    let (open, close) = if tail.is_empty() {
        ("(", ")")
    } else {
        ("", tail)
    };
    div()
        .flex()
        .child(format!("{label}{open}"))
        .child(div().underline().child(key))
        .child(close)
}

impl Render for FindWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.map.read(cx).search_status();
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.render_field(Field::Query, s.is_error, cx))
            .when(self.mode == Mode::Replace, |d| {
                d.child(self.render_field(Field::Replacement, false, cx))
            })
            .child(
                div()
                    .relative()
                    .mt(px(8.))
                    .w(px(140.))
                    .pt(px(10.))
                    .pb(px(5.))
                    .px(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .border_1()
                    .border_color(rgb(0xc8c8c8))
                    .child(
                        div()
                            .absolute()
                            .top(px(-9.))
                            .left(px(6.))
                            .px(px(3.))
                            .bg(rgb(0xf0f0f0))
                            .child("搜尋選項"),
                    )
                    .children(
                        (0..OPTIONS)
                            .map(|i| self.render_option(i, s.options[i], window, cx))
                            .collect::<Vec<_>>(),
                    ),
            );
        let buttons: Vec<_> = self
            .mode
            .actions()
            .iter()
            .enumerate()
            .map(|(i, &a)| self.render_button(i, a, window, cx))
            .collect();
        div()
            .id("find-window")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .p(px(12.))
            .pt(px(8.))
            .pb(px(4.))
            .bg(rgb(0xf0f0f0))
            .text_color(black())
            .text_size(px(12.))
            .line_height(px(18.))
            .font_family("Microsoft JhengHei UI")
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &TabKey, w, cx| this.on_tab(false, w, cx)))
            .on_action(cx.listener(|this, _: &ShiftTabKey, w, cx| this.on_tab(true, w, cx)))
            .on_action(cx.listener(|this, _: &FindUp, w, cx| this.on_arrow(true, w, cx)))
            .on_action(cx.listener(|this, _: &FindDown, w, cx| this.on_arrow(false, w, cx)))
            .capture_key_down(cx.listener(Self::on_key))
            // 點空白處不搶焦點，只收起歷史清單。
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    this.dropdown = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(12.))
                    .child(left)
                    .child(
                        div()
                            .flex_none()
                            .w(px(120.))
                            .flex()
                            .flex_col()
                            .gap(px(BUTTON_GAP))
                            .children(buttons),
                    ),
            )
            // 最下面一列：左邊是說明，右邊是個數。
            .child(
                div()
                    .flex_none()
                    .h(px(18.))
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(if s.is_error {
                                rgb(0xc42b1c)
                            } else {
                                rgb(0x606060)
                            })
                            .child(s.note),
                    )
                    .child(div().flex_none().whitespace_nowrap().child(s.count)),
            )
            .children(self.render_history(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, Mode, Stop};

    #[test]
    fn tab_follows_the_layout() {
        let (query, with) = (Stop::Field(Field::Query), Stop::Field(Field::Replacement));
        let (b, o) = (Stop::Button, Stop::Option);
        assert_eq!(
            Mode::Replace.stops(),
            [query, b(0), with, b(1), b(2), o(0), o(1), o(2), o(3)]
        );
        assert_eq!(
            Mode::Find.stops(),
            [query, b(0), b(1), o(0), o(1), o(2), o(3)]
        );
        assert_eq!(Mode::Find.tab(Some(o(3)), false, |_| true), query);
        assert_eq!(Mode::Find.tab(Some(query), true, |_| true), o(3));
        assert_eq!(Mode::Find.tab(None, false, |_| true), query);
        // 停用的按鈕跳過；從停用的按鈕出發時接著往下走。
        let no_buttons = |s: Stop| !matches!(s, Stop::Button(_));
        assert_eq!(Mode::Replace.tab(Some(query), false, no_buttons), with);
        assert_eq!(Mode::Replace.tab(Some(b(2)), false, no_buttons), o(0));
        assert_eq!(Mode::Replace.tab(Some(o(0)), true, no_buttons), with);
    }

    #[test]
    fn arrows_stay_in_their_group() {
        let (b, o) = (Stop::Button, Stop::Option);
        assert_eq!(Mode::Find.arrow(o(3), false, |_| true), Some(o(0)));
        assert_eq!(Mode::Find.arrow(b(0), true, |_| true), Some(b(1)));
        // 取代的三個按鈕是一組，中間不會停在文字框。
        assert_eq!(Mode::Replace.arrow(b(0), false, |_| true), Some(b(1)));
        assert_eq!(
            Mode::Replace.arrow(Stop::Field(Field::Query), false, |_| true),
            None
        );
        let only_find_all = |s: Stop| s == b(1);
        assert_eq!(Mode::Find.arrow(b(0), false, only_find_all), Some(b(1)));
        assert_eq!(Mode::Find.arrow(b(1), false, only_find_all), None);
    }
}
