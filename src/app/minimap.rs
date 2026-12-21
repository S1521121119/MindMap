//! 右下角的小地圖：整張圖縮小顯示，藍框是目前看得到的範圍；按住拖曳可移動畫面。

use std::rc::Rc;

use gpui_kit::*;

use super::MapView;
use super::paint::{ACCENT, LEVEL_COLORS, bounds_of, color, color_a};
use crate::layout::{BoxKind, Layout, Rect};

const MAX_W: f32 = 200.0;
const MAX_H: f32 = 150.0;
const MIN_W: f32 = 80.0;
const MIN_H: f32 = 50.0;
const PAD: f32 = 6.0;
const MARGIN: f32 = 12.0;
/// 小圖不比原圖的 1/4 大，小圖面時框不會撐滿。
const MAX_SCALE: f32 = 0.25;

/// 小地圖在畫布中的位置（畫布左上角為原點）與縮放。
#[derive(Clone, Copy)]
struct Geom {
    rect: Rect,
    scale: f32,
    /// 圖座標 (0, 0) 在小地圖裡的位置。
    content_x: f32,
    content_y: f32,
}

impl Geom {
    fn new(layout: &Layout, view_w: f32, view_h: f32) -> Option<Geom> {
        if layout.boxes.is_empty() || layout.width <= 0.0 || layout.height <= 0.0 {
            return None;
        }
        let scale = ((MAX_W - 2.0 * PAD) / layout.width)
            .min((MAX_H - 2.0 * PAD) / layout.height)
            .min(MAX_SCALE);
        let w = (layout.width * scale + 2.0 * PAD).max(MIN_W);
        let h = (layout.height * scale + 2.0 * PAD).max(MIN_H);
        if view_w < w + 2.0 * MARGIN || view_h < h + 2.0 * MARGIN {
            return None;
        }
        let rect = Rect::new(view_w - w - MARGIN, view_h - h - MARGIN, w, h);
        Some(Geom {
            rect,
            scale,
            content_x: rect.x + (w - layout.width * scale) / 2.0,
            content_y: rect.y + (h - layout.height * scale) / 2.0,
        })
    }

    fn to_mini(self, r: Rect) -> Rect {
        Rect::new(
            self.content_x + r.x * self.scale,
            self.content_y + r.y * self.scale,
            r.w * self.scale,
            r.h * self.scale,
        )
    }

    /// 小地圖上的點換成圖座標。
    fn to_graph(self, x: f32, y: f32) -> (f32, f32) {
        (
            (x - self.content_x) / self.scale,
            (y - self.content_y) / self.scale,
        )
    }
}

impl MapView {
    fn minimap_geom(&self) -> Option<Geom> {
        let (vw, vh) = self.view_size();
        Geom::new(&self.map.layout, vw, vh)
    }

    /// 畫面看得到的範圍（圖座標）。
    fn visible_graph_rect(&self) -> Rect {
        let (vw, vh) = self.view_size();
        Rect::new(
            -self.origin.0,
            -(self.origin.1 + self.center_offset()),
            vw,
            vh,
        )
    }

    /// 把畫面中心移到小地圖上的這一點（畫布座標）。
    fn minimap_pan_to(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(g) = self.minimap_geom() else { return };
        let local = (
            f32::from(p.x - self.viewport.origin.x),
            f32::from(p.y - self.viewport.origin.y),
        );
        let (gx, gy) = g.to_graph(local.0, local.1);
        let (vw, vh) = self.view_size();
        let center = self.center_offset();
        self.set_origin(vw / 2.0 - gx, vh / 2.0 - gy - center);
        cx.notify();
    }

    /// 小地圖元素；放在畫布區域裡，蓋住下面的畫布滑鼠事件。
    pub(super) fn render_minimap(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let g = self.minimap_geom()?;
        let layout: Rc<Layout> = self.map.layout.clone();
        let visible = self.visible_graph_rect();
        let view = cx.entity();
        let r = g.rect;
        let el = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::BlockMouse),
            move |bounds, hitbox, window, _cx| {
                // 畫布座標 → 視窗座標：元素左上角是 (r.x, r.y)。
                let o = point(bounds.origin.x - px(r.x), bounds.origin.y - px(r.y));
                window.paint_quad(quad(
                    bounds,
                    px(3.),
                    color_a((255, 255, 255), 0.92),
                    px(1.),
                    color((150, 150, 150)),
                    BorderStyle::Solid,
                ));
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for b in layout.boxes.iter().filter(|b| b.kind == BoxKind::Normal) {
                        let pair = LEVEL_COLORS[b.depth % LEVEL_COLORS.len()];
                        let c = pair[1];
                        let mut m = g.to_mini(b.rect);
                        m.w = m.w.max(1.0);
                        m.h = m.h.max(1.0);
                        window.paint_quad(fill(bounds_of(m, o), color(c)));
                    }
                    // 看得到的範圍可能比整張圖大：框限制在小地圖內，四邊都看得到。
                    let v = clamp_rect(g.to_mini(visible), r.inflate(-1.0));
                    window.paint_quad(quad(
                        bounds_of(v, o),
                        px(0.),
                        color_a(ACCENT, 0.12),
                        px(1.5),
                        color(ACCENT),
                        BorderStyle::Solid,
                    ));
                });
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);

                let v = view.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && e.button == MouseButton::Left
                        && hb.is_hovered(window)
                    {
                        v.update(cx, |this, cx| {
                            this.minimap_drag = true;
                            this.minimap_pan_to(e.position, cx);
                        });
                    }
                });
                let v = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| {
                            if this.minimap_drag {
                                if e.pressed_button == Some(MouseButton::Left) {
                                    this.minimap_pan_to(e.position, cx);
                                } else {
                                    this.minimap_drag = false;
                                }
                            }
                        });
                    }
                });
                let v = view.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        v.update(cx, |this, _| this.minimap_drag = false);
                    }
                });
            },
        )
        .size_full();
        Some(
            div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .shadow_md()
                .child(el)
                .into_any_element(),
        )
    }
}

fn clamp_rect(v: Rect, within: Rect) -> Rect {
    let x = v.x.max(within.x);
    let y = v.y.max(within.y);
    let right = v.right().min(within.right());
    let bottom = v.bottom().min(within.bottom());
    Rect::new(x, y, (right - x).max(2.0), (bottom - y).max(2.0))
}
