//! 匯出圖片（§10.7、§12 D13）：依螢幕用的同一份排版產生 SVG，再用 resvg 畫成 PNG。
//! 只畫節點、連線、編號、展開鈕與文件圖示；不畫選取、多選、待剪下、拖曳預覽與佔位方塊。

use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use gpui_kit::{Hsla, Rgba, black, white};
use resvg::{tiny_skia, usvg};

use super::paint::{
    CHECK_ACCENT, CHECK_BACK, CHECK_BAR, CHECK_BORDER, CHECK_DERIVED_BACK, CHECK_DESIGN,
    CHECK_MARK, CHECK_RADIUS, DONE_TEXT, FONT_PX, LEVEL_COLORS, border_of, color,
};
use crate::layout::{BoxKind, LBox, Layout, Rect};
use crate::tree::TaskState;

/// 單邊最多像素；超過就請使用者先縮小。
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 120_000_000;
/// 和畫面一樣：英數用 Consolas，其他字（中日韓等）用系統的正黑體，找不到時再由 resvg 從系統字型補。
const LATIN_FONTS: &str = "Consolas, monospace";
const CJK_FONTS: &str =
    "'Microsoft JhengHei UI', 'Microsoft JhengHei', 'Microsoft YaHei UI', sans-serif";
/// Consolas 的上緣與下緣（em），用來把基線放到和 GPUI 相同的位置。
const ASCENT: f32 = 0.92;
const DESCENT: f32 = 0.25;

pub struct Png {
    /// PNG 檔的內容。
    pub bytes: Vec<u8>,
    /// 原始像素（複製到剪貼簿時轉成 DIB）。
    pixels: tiny_skia::Pixmap,
    pub width: u32,
    pub height: u32,
    /// 每個圖面單位的像素數（螢幕的縮放比例），預覽時用它換回邏輯尺寸。
    pub pixel_scale: f32,
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

/// 每個方塊、每一行、每一段字（見 [`font_runs`]）的起點，相對於行首，已乘上縮放。
/// 每段各自是一個 `<text>`：resvg 在同一個 `<text>` 裡混用字型時會把 Consolas 畫成粗體。
pub type RunOffsets = Vec<Vec<Vec<f32>>>;

/// 用畫面的字寬量出每段字的起點（`measure` 是 100% 縮放下的寬度）。
pub fn run_offsets(layout: &Layout, measure: &mut dyn FnMut(&str) -> f32) -> RunOffsets {
    layout
        .boxes
        .iter()
        .map(|b| {
            b.lines
                .iter()
                .map(|line| {
                    let mut start = 0;
                    font_runs(line)
                        .into_iter()
                        .map(|(_, run)| {
                            let x = if start == 0 {
                                0.0
                            } else {
                                measure(&line[..start]) * layout.scale
                            };
                            start += run.len();
                            x
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// 整張圖畫成 PNG，`pixel_scale` 是螢幕的縮放比例（和畫面上看到的像素一致）。可以在背景執行緒呼叫。
pub fn render(layout: &Layout, offsets: &RunOffsets, pixel_scale: f32) -> Result<Png, String> {
    let pixel_scale = pixel_scale.max(1.0);
    let svg_w = layout.width.ceil().max(1.0) as u32;
    let svg_h = layout.height.ceil().max(1.0) as u32;
    let width = (svg_w as f32 * pixel_scale).ceil() as u32;
    let height = (svg_h as f32 * pixel_scale).ceil() as u32;
    if width > MAX_SIDE || height > MAX_SIDE || width as u64 * height as u64 > MAX_PIXELS {
        return Err(format!(
            "圖片太大（{width}×{height}），請縮小顯示比例或摺疊部分節點後再匯出。"
        ));
    }
    let svg = to_svg(layout, offsets, svg_w, svg_h);
    let options = usvg::Options {
        fontdb: fonts(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(&svg, &options).map_err(|e| format!("無法產生圖片：{e}"))?;
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("無法配置圖片記憶體。")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(pixel_scale, pixel_scale),
        &mut pixmap.as_mut(),
    );
    let bytes = pixmap
        .encode_png()
        .map_err(|e| format!("無法編碼 PNG：{e}"))?;
    Ok(Png {
        bytes,
        pixels: pixmap,
        width,
        height,
        pixel_scale,
    })
}

fn hex(c: Hsla) -> String {
    let c: Rgba = c.into();
    let v = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", v(c.r), v(c.g), v(c.b))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn to_svg(layout: &Layout, offsets: &RunOffsets, width: u32, height: u32) -> String {
    let s = layout.scale;
    let drawn = |b: &LBox| b.kind == BoxKind::Normal;
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><rect width="100%" height="100%" fill="white"/>"#
    );
    let edge_w = 1.2 * s.max(0.5);
    for &(p, c) in &layout.edges {
        let (from, to) = (&layout.boxes[p], &layout.boxes[c]);
        if !drawn(from) || !drawn(to) {
            continue;
        }
        let (x1, y1) = (from.rect.right(), from.rect.center_y());
        let (x2, y2) = (to.rect.x, to.rect.center_y());
        let mid = (x1 + x2) / 2.0;
        let _ = write!(
            out,
            r#"<path d="M{x1} {y1} C{mid} {y1} {mid} {y2} {x2} {y2}" fill="none" stroke="black" stroke-width="{edge_w}"/>"#
        );
    }
    for (i, b) in layout.boxes.iter().enumerate().filter(|(_, b)| drawn(b)) {
        draw_box(
            &mut out,
            b,
            offsets.get(i).map_or(&[][..], |o| &o[..]),
            layout,
        );
    }
    out.push_str("</svg>");
    out
}

fn draw_box(out: &mut String, b: &LBox, offsets: &[Vec<f32>], layout: &Layout) {
    let s = layout.scale;
    let pair = LEVEL_COLORS[b.depth % LEVEL_COLORS.len()];
    let fill = color(if b.color_b { pair[1] } else { pair[0] });
    let border = border_of(fill);
    // GPUI 的框線畫在矩形內側；SVG 的線以路徑為中心，所以往內縮半個線寬。
    let bw = 1.5 * s.max(0.5);
    let r = b.rect;
    let radius = if b.rounded { 6.0 * s } else { 0.0 };
    let _ = write!(
        out,
        r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{radius}" fill="{}" stroke="{}" stroke-width="{bw}"/>"#,
        r.x + bw / 2.0,
        r.y + bw / 2.0,
        (r.w - bw).max(0.0),
        (r.h - bw).max(0.0),
        hex(fill),
        hex(border),
    );

    let font_px = FONT_PX * s;
    let line_h = layout.line_height * s;
    let baseline =
        |top: f32| top + (line_h - (ASCENT + DESCENT) * font_px) / 2.0 + ASCENT * font_px;
    let done = b.task == Some(TaskState::Done);
    let mut text = |x: f32, top: f32, t: &str, run_x: Option<&Vec<f32>>, name: bool| {
        let strike = name && done;
        let fill = hex(if strike { color(DONE_TEXT) } else { black() });
        let deco = if strike {
            r#" text-decoration="line-through""#
        } else {
            ""
        };
        for (k, (latin, run)) in font_runs(t).into_iter().enumerate() {
            let family = if latin { LATIN_FONTS } else { CJK_FONTS };
            let dx = run_x.and_then(|o| o.get(k)).copied().unwrap_or(0.0);
            let _ = write!(
                out,
                r#"<text x="{}" y="{}" font-family="{family}" font-size="{font_px}" fill="{fill}"{deco} xml:space="preserve">{}</text>"#,
                x + dx,
                baseline(top),
                escape(run),
            );
        }
    };
    if let Some(num) = &b.number {
        text(b.number_x, b.line_top(0, layout), num, None, false);
    }
    for (i, l) in b.lines.iter().enumerate() {
        text(b.name_x, b.line_top(i, layout), l, offsets.get(i), true);
    }
    if let (Some(c), Some(task)) = (b.check, b.task) {
        draw_check(out, c, task, b.derived);
    }

    if let Some(e) = b.expander {
        draw_expander(out, e, b.expanded, border, s);
    }
    if let Some(d) = b.doc_icon {
        draw_doc_icon(out, d, border);
    }
}

/// 依字型切段：Consolas 有的字（拉丁、希臘、斯拉夫字母與一般標點）一段，其他字一段。
fn font_runs(t: &str) -> Vec<(bool, &str)> {
    let latin = |c: char| (c as u32) < 0x2000;
    let mut runs = Vec::new();
    let mut start = 0;
    let mut current = None;
    for (i, c) in t.char_indices() {
        let l = latin(c);
        if current.is_some_and(|cur| cur != l) {
            runs.push((current.unwrap_or(true), &t[start..i]));
            start = i;
        }
        current = Some(l);
    }
    if let Some(l) = current {
        runs.push((l, &t[start..]));
    }
    runs
}

/// 把圖片放上剪貼簿：PNG（保留原樣）和 DIB（小畫家、聊天軟體等只認這個格式）。
#[cfg(windows)]
pub fn copy_to_clipboard(png: &Png) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_DIB: u32 = 8;
    let fail = |e: windows::core::Error| format!("無法複製圖片到剪貼簿：{e}");

    fn global(bytes: &[u8]) -> windows::core::Result<HGLOBAL> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(h));
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            Ok(h)
        }
    }
    fn put(format: u32, bytes: &[u8]) -> windows::core::Result<()> {
        let h = global(bytes)?;
        // 成功後記憶體歸剪貼簿所有；失敗時自己釋放。
        if let Err(e) = unsafe { SetClipboardData(format, Some(HANDLE(h.0))) } {
            let _ = unsafe { GlobalFree(Some(h)) };
            return Err(e);
        }
        Ok(())
    }

    let dib = dib_bytes(png);
    unsafe { OpenClipboard(None) }.map_err(fail)?;
    let result = (|| {
        unsafe { EmptyClipboard() }?;
        put(
            unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) },
            &png.bytes,
        )?;
        put(CF_DIB, &dib)
    })();
    let _ = unsafe { CloseClipboard() };
    result.map_err(fail)
}

/// 32 位元、由下往上的 DIB（BITMAPINFOHEADER + BGRA 像素）。背景不透明，不必處理預乘。
#[cfg(windows)]
fn dib_bytes(png: &Png) -> Vec<u8> {
    let (w, h) = (png.width as usize, png.height as usize);
    let mut out = Vec::with_capacity(40 + w * h * 4);
    for v in [40u32, png.width, png.height] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, (w * h * 4) as u32, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let data = png.pixels.data();
    for row in (0..h).rev() {
        for px in data[row * w * 4..(row + 1) * w * 4].chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
    }
    out
}

fn draw_expander(out: &mut String, e: Rect, expanded: bool, border: Hsla, s: f32) {
    let (stroke, white) = (hex(border), hex(white()));
    let _ = write!(
        out,
        r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{white}" stroke="{stroke}" stroke-width="1"/>"#,
        e.x + 0.5,
        e.y + 0.5,
        e.w - 1.0,
        e.h - 1.0,
    );
    let pad = 2.0 * s.max(0.5);
    let (cx, cy) = (e.x + e.w / 2.0, e.y + e.h / 2.0);
    let mut d = format!("M{} {cy} L{} {cy}", e.x + pad, e.right() - pad);
    if !expanded {
        let _ = write!(d, " M{cx} {} L{cx} {}", e.y + pad, e.bottom() - pad);
    }
    let _ = write!(
        out,
        r#"<path d="{d}" stroke="{stroke}" stroke-width="1" fill="none"/>"#
    );
}

/// 推算父節點（`derived`）畫外框款：白底、藍框、藍色記號。
fn draw_check(out: &mut String, c: Rect, task: TaskState, derived: bool) {
    let u = c.w / CHECK_DESIGN;
    if task == TaskState::ToDo || derived {
        let (back, border) = if derived {
            (CHECK_DERIVED_BACK, CHECK_ACCENT)
        } else {
            (CHECK_BACK, CHECK_BORDER)
        };
        let _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{}" stroke="{}" stroke-width="{u}"/>"#,
            c.x + 0.5 * u,
            c.y + 0.5 * u,
            c.w - u,
            c.h - u,
            (CHECK_RADIUS - 0.5) * u,
            hex(color(back)),
            hex(color(border)),
        );
    }
    if task == TaskState::ToDo {
        return;
    }
    if !derived {
        let _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{}"/>"#,
            c.x,
            c.y,
            c.w,
            c.h,
            CHECK_RADIUS * u,
            hex(color(CHECK_ACCENT)),
        );
    }
    let mark = if derived {
        hex(color(CHECK_ACCENT))
    } else {
        "white".to_string()
    };
    let points: &[(f32, f32)] = if task == TaskState::OnGoing {
        &CHECK_BAR
    } else {
        &CHECK_MARK
    };
    let d: Vec<String> = points
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| {
            format!(
                "{}{} {}",
                if i == 0 { "M" } else { "L" },
                c.x + x * u,
                c.y + y * u
            )
        })
        .collect();
    let _ = write!(
        out,
        r#"<path d="{}" fill="none" stroke="{mark}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
        d.join(" "),
        (1.5 * u).max(1.0),
    );
}

fn draw_doc_icon(out: &mut String, d: Rect, border: Hsla) {
    let fold = (d.w * 0.4).max(2.0);
    let (x, y, right, bottom) = (d.x, d.y, d.right(), d.bottom());
    let paper = format!(
        "M{x} {y} L{} {y} L{right} {} L{right} {bottom} L{x} {bottom} Z",
        right - fold,
        y + fold
    );
    let stroke = hex(border);
    let _ = write!(
        out,
        r#"<path d="{paper}" fill="white" stroke="{stroke}" stroke-width="1"/>"#
    );
    let mut lines = format!(
        "M{} {y} L{} {} L{right} {}",
        right - fold,
        right - fold,
        y + fold,
        y + fold
    );
    for k in [0.55, 0.78] {
        let ly = y + d.h * k;
        let _ = write!(
            lines,
            " M{} {ly} L{} {ly}",
            x + d.w * 0.22,
            right - d.w * 0.22
        );
    }
    let _ = write!(
        out,
        r#"<path d="{lines}" fill="none" stroke="{stroke}" stroke-width="1"/>"#
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Options, layout};
    use crate::tree::{NodeId, Tree};

    #[test]
    fn renders_png_of_layout_size() {
        let mut tree = Tree::new();
        tree.add_path(&["A", "B 中文"]);
        tree.add_path(&["A", "C"]);
        let yes = |_: NodeId| true;
        let no = |_: NodeId| false;
        let measure = |t: &str| t.chars().count() as f32 * 8.0;
        let o = Options {
            selected: None,
            is_expanded: &yes,
            show_index: true,
            show_child_count: false,
            zoom: 1.0,
            placeholder: None,
            preview: None,
            is_cut: &no,
            has_doc: &yes,
            measure: &measure,
            line_height: 18.0,
            task_filter: Default::default(),
        };
        let l = layout(&tree, &o);
        let offsets = run_offsets(&l, &mut |t: &str| t.chars().count() as f32 * 8.0);
        assert_eq!(offsets[1][0], vec![0.0, 16.0]);
        let png = render(&l, &offsets, 2.0).unwrap();
        assert_eq!(
            (png.width, png.height),
            (l.width.ceil() as u32 * 2, l.height.ceil() as u32 * 2)
        );
        assert_eq!(&png.bytes[1..4], b"PNG");
    }

    #[test]
    fn font_runs_split_latin_and_cjk() {
        assert_eq!(
            font_runs("Logs 很長 x"),
            vec![(true, "Logs "), (false, "很長"), (true, " x")]
        );
        assert_eq!(font_runs("中文"), vec![(false, "中文")]);
        assert!(font_runs("").is_empty());
    }
}
