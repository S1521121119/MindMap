//! 依排版結果繪製（§7.7）。座標都是圖座標，加上 `origin` 換成視窗座標。

use std::collections::HashSet;

use gpui_kit::*;

use crate::interaction::{Zone, ZoneKind};
use crate::layout::{BoxKind, LBox, Layout, Rect};
use crate::tree::{NodeId, TaskState};

pub const FONT_FAMILY: &str = "Consolas";
pub const FONT_PX: f32 = 14.67;

/// LEVEL_COLORS：每組是 A 色、B 色。
pub(super) const LEVEL_COLORS: [[(u8, u8, u8); 2]; 6] = [
    [(246, 235, 223), (224, 189, 153)],
    [(223, 246, 223), (153, 224, 153)],
    [(236, 223, 246), (196, 153, 224)],
    [(246, 243, 223), (224, 215, 153)],
    [(223, 246, 240), (153, 224, 208)],
    [(236, 246, 223), (196, 224, 153)],
];
const DIMMED: (u8, u8, u8) = (170, 170, 170);
pub const ACCENT: (u8, u8, u8) = (0, 120, 215);
/// 勾選框（CascadeCheckBox 的配色）：框線、空框底色、填滿的藍。
pub(super) const CHECK_BORDER: (u8, u8, u8) = (0x62, 0x62, 0x62);
pub(super) const CHECK_BACK: (u8, u8, u8) = (0xF3, 0xF3, 0xF3);
pub(super) const CHECK_ACCENT: (u8, u8, u8) = (0x00, 0x5F, 0xB8);
/// 推算父節點（外框款）的底色。
pub(super) const CHECK_DERIVED_BACK: (u8, u8, u8) = (0xFF, 0xFF, 0xFF);
/// Done 的名稱文字顏色。
pub(super) const DONE_TEXT: (u8, u8, u8) = (128, 128, 128);
/// 勾選框的設計尺寸與圓角（13×13，對應 CascadeCheckBox）。
pub(super) const CHECK_DESIGN: f32 = 13.0;
pub(super) const CHECK_RADIUS: f32 = 2.5;
/// 勾選框裡白色記號的折點（設計座標）。
pub(super) const CHECK_BAR: [(f32, f32); 2] = [(3.5, 6.5), (9.5, 6.5)];
pub(super) const CHECK_MARK: [(f32, f32); 3] = [(3.5, 6.75), (5.5, 8.75), (9.5, 4.75)];
const GHOST_OPACITY: f32 = 0.45;

pub fn color(c: (u8, u8, u8)) -> Hsla {
    Rgba {
        r: c.0 as f32 / 255.0,
        g: c.1 as f32 / 255.0,
        b: c.2 as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

pub fn color_a(c: (u8, u8, u8), alpha: f32) -> Hsla {
    let mut h = color(c);
    h.a = alpha;
    h
}

/// 往白色調淡 `t`（0 不變，1 全白）。半透明圖層也用它：背景是白色，所以和疊 0.45 的效果相同，
/// 而且重疊處不會更深。
fn toward_white(c: Hsla, t: f32) -> Hsla {
    let rgba: Rgba = c.into();
    let mix = |v: f32| v + (1.0 - v) * t;
    Rgba {
        r: mix(rgba.r),
        g: mix(rgba.g),
        b: mix(rgba.b),
        a: 1.0,
    }
    .into()
}

pub(super) fn border_of(fill: Hsla) -> Hsla {
    Hsla {
        l: fill.l * 0.5,
        ..fill
    }
}

pub fn bounds_of(r: Rect, origin: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        point(origin.x + px(r.x), origin.y + px(r.y)),
        size(px(r.w), px(r.h)),
    )
}

/// 四邊對齊裝置像素：GPUI 各自取整位置與大小，小數座標在 150% 等縮放下會讓框線上下或左右差一個像素。
fn snap(b: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
    let sf = window.scale_factor();
    let edge = |v: Pixels| px((f32::from(v) * sf).round() / sf);
    let (x0, y0) = (edge(b.origin.x), edge(b.origin.y));
    let (x1, y1) = (
        edge(b.origin.x + b.size.width),
        edge(b.origin.y + b.size.height),
    );
    Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0))
}

/// 把 `b` 往外擴 `d` 個邏輯像素，再對齊裝置像素。
fn snap_inflate(b: Bounds<Pixels>, d: f32, window: &Window) -> Bounds<Pixels> {
    let b = snap(b, window);
    Bounds::new(
        point(b.origin.x - px(d), b.origin.y - px(d)),
        size(b.size.width + px(2.0 * d), b.size.height + px(2.0 * d)),
    )
}

pub fn shape(text: &str, font_px: f32, color: Hsla, window: &Window) -> ShapedLine {
    shape_styled(text, font_px, color, false, window)
}

/// `strike` 為 true 時加刪除線（Done 的 TaskNode）。
pub fn shape_styled(
    text: &str,
    font_px: f32,
    color: Hsla,
    strike: bool,
    window: &Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font(FONT_FAMILY),
        color,
        background_color: None,
        underline: None,
        strikethrough: strike.then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: Some(color),
        }),
    };
    window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(font_px),
        &[run],
        None,
    )
}

pub struct PaintInput<'a> {
    pub layout: &'a Layout,
    pub origin: Point<Pixels>,
    pub marks: &'a HashSet<NodeId>,
    pub show_marks: bool,
    pub marquee: Option<Rect>,
    /// 拖曳中：目標節點的方塊（視窗座標以 `zone_origin` 換算）、插入區塊、啟用中的區塊。
    pub drop: Option<DropPaint<'a>>,
}

pub struct DropPaint<'a> {
    pub target: Rect,
    pub zones: &'a [Zone],
    pub active: Option<ZoneKind>,
    pub origin: Point<Pixels>,
}

pub fn paint(input: &PaintInput, window: &mut Window, cx: &mut App) {
    let layout = input.layout;
    let o = input.origin;
    let s = layout.scale;

    // 不透明的連線與方塊，再畫半透明的（預先和白色混色）。
    for pass_translucent in [false, true] {
        for &(p, c) in &layout.edges {
            let child = &layout.boxes[c];
            if child.translucent() != pass_translucent {
                continue;
            }
            let parent = &layout.boxes[p];
            let line = if pass_translucent {
                toward_white(black(), 1.0 - GHOST_OPACITY)
            } else {
                black()
            };
            paint_edge(parent.rect, child.rect, o, 1.2 * s.max(0.5), line, window);
        }
        for b in layout
            .boxes
            .iter()
            .filter(|b| b.translucent() == pass_translucent)
        {
            paint_box(b, layout, o, window, cx);
        }
    }

    if input.show_marks {
        for b in layout.boxes.iter().filter(|b| b.kind == BoxKind::Normal) {
            if b.node.is_some_and(|n| input.marks.contains(&n)) {
                let bounds = snap(bounds_of(b.rect, o), window);
                window.paint_quad(fill(bounds, color_a(ACCENT, 80.0 / 255.0)));
                let outer = snap_inflate(bounds_of(b.rect, o), 2.0, window);
                window.paint_quad(quad(
                    outer,
                    px(0.),
                    transparent_black(),
                    px(2.),
                    color(ACCENT),
                    BorderStyle::Solid,
                ));
            }
        }
    }

    // 選取框最後畫，不被半透明圖層蓋住。
    for b in layout.boxes.iter().filter(|b| b.selected) {
        // 擴的距離取整數裝置像素，四邊間隙一致。
        let sf = window.scale_factor();
        let d = ((1.5 / 2.0 * s + 1.0 + 2.0) * sf).round() / sf;
        let r = snap_inflate(bounds_of(b.rect, o), d, window);
        window.paint_quad(quad(
            r,
            px(0.),
            transparent_black(),
            px(2.),
            color((255, 0, 0)),
            BorderStyle::Solid,
        ));
    }

    if let Some(m) = input.marquee {
        let r = bounds_of(m, o);
        window.paint_quad(quad(
            r,
            px(0.),
            color_a(ACCENT, 40.0 / 255.0),
            px(1.),
            color(ACCENT),
            BorderStyle::Solid,
        ));
    }

    if let Some(d) = &input.drop {
        paint_drop(d, window);
    }
}

fn paint_edge(from: Rect, to: Rect, o: Point<Pixels>, width: f32, line: Hsla, window: &mut Window) {
    let start = point(o.x + px(from.right()), o.y + px(from.center_y()));
    let end = point(o.x + px(to.x), o.y + px(to.center_y()));
    let mid = (start.x + end.x) / 2.0;
    let mut b = PathBuilder::stroke(px(width));
    b.move_to(start);
    b.cubic_bezier_to(end, point(mid, start.y), point(mid, end.y));
    if let Ok(path) = b.build() {
        window.paint_path(path, line);
    }
}

fn paint_box(b: &LBox, layout: &Layout, o: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let s = layout.scale;
    let pair = LEVEL_COLORS[b.depth % 6];
    let base = color(if b.color_b { pair[1] } else { pair[0] });
    let (mut bg, mut border, mut text, style) = match b.kind {
        BoxKind::Normal | BoxKind::Ghost => (base, border_of(base), black(), BorderStyle::Solid),
        BoxKind::Placeholder => (white(), border_of(base), black(), BorderStyle::Dashed),
        BoxKind::Leaving => (
            toward_white(base, 0.6),
            color(DIMMED),
            color(DIMMED),
            BorderStyle::Dashed,
        ),
    };
    if b.translucent() {
        let t = 1.0 - GHOST_OPACITY;
        bg = toward_white(bg, t);
        border = toward_white(border, t);
        text = toward_white(text, t);
    }
    let bounds = snap(bounds_of(b.rect, o), window);
    let radius = if b.rounded { px(6.0 * s) } else { px(0.) };
    window.paint_quad(quad(
        bounds,
        radius,
        bg,
        px(1.5 * s.max(0.5)),
        border,
        style,
    ));

    let font_px = FONT_PX * s;
    let line_h = px(layout.line_height * s);
    if let Some(num) = &b.number {
        let line = shape(num, font_px, text, window);
        let _ = line.paint(
            point(o.x + px(b.number_x), o.y + px(b.line_top(0, layout))),
            line_h,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }
    let done = b.task == Some(TaskState::Done);
    let name_color = if done {
        let c = color(DONE_TEXT);
        if b.translucent() {
            toward_white(c, 1.0 - GHOST_OPACITY)
        } else {
            c
        }
    } else {
        text
    };
    for (i, l) in b.lines.iter().enumerate() {
        let line = shape_styled(l, font_px, name_color, done, window);
        let _ = line.paint(
            point(o.x + px(b.name_x), o.y + px(b.line_top(i, layout))),
            line_h,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }

    if let (Some(c), Some(task)) = (b.check, b.task) {
        paint_check(c, task, b.derived, b.translucent(), o, window);
    }

    if let Some(e) = b.expander {
        let r = bounds_of(e, o);
        window.paint_quad(quad(r, px(0.), white(), px(1.), border, BorderStyle::Solid));
        let pad = 2.0 * s.max(0.5);
        let cx_ = e.x + e.w / 2.0;
        let cy = e.y + e.h / 2.0;
        let mut h = PathBuilder::stroke(px(1.0));
        h.move_to(point(o.x + px(e.x + pad), o.y + px(cy)));
        h.line_to(point(o.x + px(e.right() - pad), o.y + px(cy)));
        if !b.expanded {
            h.move_to(point(o.x + px(cx_), o.y + px(e.y + pad)));
            h.line_to(point(o.x + px(cx_), o.y + px(e.bottom() - pad)));
        }
        if let Ok(p) = h.build() {
            window.paint_path(p, border);
        }
    }

    if let Some(d) = b.doc_icon {
        let fold = (d.w * 0.4).max(2.0);
        let mut paper = PathBuilder::fill();
        paper.move_to(point(o.x + px(d.x), o.y + px(d.y)));
        paper.line_to(point(o.x + px(d.right() - fold), o.y + px(d.y)));
        paper.line_to(point(o.x + px(d.right()), o.y + px(d.y + fold)));
        paper.line_to(point(o.x + px(d.right()), o.y + px(d.bottom())));
        paper.line_to(point(o.x + px(d.x), o.y + px(d.bottom())));
        paper.close();
        if let Ok(p) = paper.build() {
            window.paint_path(p, white());
        }
        let mut outline = PathBuilder::stroke(px(1.0));
        outline.move_to(point(o.x + px(d.x), o.y + px(d.y)));
        outline.line_to(point(o.x + px(d.right() - fold), o.y + px(d.y)));
        outline.line_to(point(o.x + px(d.right()), o.y + px(d.y + fold)));
        outline.line_to(point(o.x + px(d.right()), o.y + px(d.bottom())));
        outline.line_to(point(o.x + px(d.x), o.y + px(d.bottom())));
        outline.close();
        outline.move_to(point(o.x + px(d.right() - fold), o.y + px(d.y)));
        outline.line_to(point(o.x + px(d.right() - fold), o.y + px(d.y + fold)));
        outline.line_to(point(o.x + px(d.right()), o.y + px(d.y + fold)));
        for k in [0.55, 0.78] {
            let y = d.y + d.h * k;
            outline.move_to(point(o.x + px(d.x + d.w * 0.22), o.y + px(y)));
            outline.line_to(point(o.x + px(d.right() - d.w * 0.22), o.y + px(y)));
        }
        if let Ok(p) = outline.build() {
            window.paint_path(p, border);
        }
    }

    if b.kind == BoxKind::Leaving {
        let inset = 3.0f32.min(b.rect.w.min(b.rect.h) / 4.0);
        let r = b.rect;
        let mut x = PathBuilder::stroke(px(1.8));
        x.move_to(point(o.x + px(r.x + inset), o.y + px(r.y + inset)));
        x.line_to(point(
            o.x + px(r.right() - inset),
            o.y + px(r.bottom() - inset),
        ));
        x.move_to(point(o.x + px(r.right() - inset), o.y + px(r.y + inset)));
        x.line_to(point(o.x + px(r.x + inset), o.y + px(r.bottom() - inset)));
        if let Ok(p) = x.build() {
            window.paint_path(p, color((255, 0, 0)));
        }
    }
}

/// TaskNode 勾選框：To Do 空框；On Going 藍底白橫線；Done 藍底白勾。
/// 推算父節點（`derived`）畫外框款：白底、藍框，記號也是藍色。
fn paint_check(
    c: Rect,
    task: TaskState,
    derived: bool,
    faded: bool,
    o: Point<Pixels>,
    window: &mut Window,
) {
    let u = c.w / CHECK_DESIGN;
    let tone = |rgb: (u8, u8, u8)| {
        let h = color(rgb);
        if faded {
            toward_white(h, 1.0 - GHOST_OPACITY)
        } else {
            h
        }
    };
    if task == TaskState::ToDo || derived {
        let inner = c.inflate(-0.5 * u);
        let (back, border) = if derived {
            (CHECK_DERIVED_BACK, CHECK_ACCENT)
        } else {
            (CHECK_BACK, CHECK_BORDER)
        };
        window.paint_quad(quad(
            bounds_of(inner, o),
            px((CHECK_RADIUS - 0.5) * u),
            tone(back),
            px(u.max(1.0)),
            tone(border),
            BorderStyle::Solid,
        ));
    }
    if task == TaskState::ToDo {
        return;
    }
    if !derived {
        window.paint_quad(quad(
            bounds_of(c, o),
            px(CHECK_RADIUS * u),
            tone(CHECK_ACCENT),
            px(0.),
            transparent_black(),
            BorderStyle::Solid,
        ));
    }
    let points: &[(f32, f32)] = if task == TaskState::OnGoing {
        &CHECK_BAR
    } else {
        &CHECK_MARK
    };
    let at = |(x, y): (f32, f32)| point(o.x + px(c.x + x * u), o.y + px(c.y + y * u));
    let mut p = PathBuilder::stroke(px((1.5 * u).max(1.0)));
    p.move_to(at(points[0]));
    for &q in &points[1..] {
        p.line_to(at(q));
    }
    if let Ok(path) = p.build() {
        window.paint_path(
            path,
            tone(if derived {
                CHECK_ACCENT
            } else {
                (255, 255, 255)
            }),
        );
    }
}

fn paint_drop(d: &DropPaint, window: &mut Window) {
    let o = d.origin;
    let strong = d.active.is_some();
    let ring = bounds_of(d.target.inflate(if strong { 3.0 } else { 2.0 }), o);
    window.paint_quad(quad(
        ring,
        px(3.),
        transparent_black(),
        px(if strong { 2.5 } else { 1.5 }),
        color_a(ACCENT, if strong { 1.0 } else { 0.5 }),
        BorderStyle::Solid,
    ));
    for z in d.zones {
        let active = d.active == Some(z.kind);
        let r = bounds_of(z.rect, o);
        window.paint_quad(quad(
            r,
            px(4.),
            color_a(ACCENT, if active { 0.18 } else { 0.07 }),
            px(1.),
            color_a(ACCENT, if active { 1.0 } else { 0.6 }),
            BorderStyle::Dashed,
        ));
        let dia = (z.rect.h.min(z.rect.w) * 0.7).min(16.0);
        if dia < 7.0 {
            continue;
        }
        let c = point(z.rect.x + z.rect.w / 2.0, z.rect.y + z.rect.h / 2.0);
        let circle = Rect::new(c.x - dia / 2.0, c.y - dia / 2.0, dia, dia);
        let (fill_c, plus) = if active {
            (color(ACCENT), white())
        } else {
            (white(), color_a(ACCENT, 0.7))
        };
        window.paint_quad(quad(
            bounds_of(circle, o),
            px(dia / 2.0),
            fill_c,
            px(1.),
            color_a(ACCENT, 0.8),
            BorderStyle::Solid,
        ));
        let arm = dia * 0.28;
        let mut p = PathBuilder::stroke(px(1.5));
        p.move_to(point(o.x + px(c.x - arm), o.y + px(c.y)));
        p.line_to(point(o.x + px(c.x + arm), o.y + px(c.y)));
        p.move_to(point(o.x + px(c.x), o.y + px(c.y - arm)));
        p.line_to(point(o.x + px(c.x), o.y + px(c.y + arm)));
        if let Ok(path) = p.build() {
            window.paint_path(path, plus);
        }
    }
}
