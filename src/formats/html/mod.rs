//! 網頁匯出（§10.7）：單一檔案、唯讀的心智圖，可展開／收合，節點文件顯示在右側面板。

pub mod markdown;

use std::collections::HashMap;
use std::fmt::Write;

use crate::tree::{NodeId, ROOT, TaskState, Tree, Uid};

const CSS: &str = include_str!("page.css");
const JS: &str = include_str!("page.js");

pub struct Page<'a> {
    pub title: &'a str,
    pub tree: &'a Tree,
    pub is_expanded: &'a dyn Fn(NodeId) -> bool,
    pub selected: Option<NodeId>,
    /// uid → 已轉好的文件 HTML 片段。沒有出現在這裡的節點不顯示文件圖示。
    pub docs: &'a HashMap<Uid, String>,
}

pub fn write(page: &Page) -> String {
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"zh-Hant\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    let _ = writeln!(out, "<title>{}</title>", escape(page.title));
    let _ = write!(out, "<style>\n{CSS}</style>\n</head>\n<body>\n");
    out.push_str("<div id=\"app\">\n<main id=\"map\" tabindex=\"-1\">\n<ul class=\"kids root\">\n");
    for &top in page.tree.children(ROOT) {
        write_node(page, top, &mut out);
    }
    out.push_str("</ul>\n</main>\n");
    out.push_str("<div id=\"splitter\" role=\"separator\" aria-orientation=\"vertical\" hidden></div>\n");
    out.push_str("<aside id=\"panel\" hidden>\n<header><span id=\"panel-title\"></span>");
    out.push_str("<button id=\"panel-close\" type=\"button\" title=\"關閉 (Esc)\" aria-label=\"關閉\">×</button></header>\n");
    out.push_str("<article id=\"doc\" tabindex=\"-1\"></article>\n</aside>\n</div>\n");
    write_templates(page, &mut out);
    let _ = write!(out, "<script>\n{JS}</script>\n</body>\n</html>\n");
    out
}

/// 一個節點：`li.node` 裡有 `.label`，有子節點時再接 `ul.kids`。
fn write_node(page: &Page, id: NodeId, out: &mut String) {
    let tree = page.tree;
    let kids = tree.children(id);
    let has_doc = has_doc(page, id);
    let mut class = String::from("node");
    if !kids.is_empty() {
        class.push_str(" branch");
        if (page.is_expanded)(id) {
            class.push_str(" open");
        }
    }
    if page.selected == Some(id) {
        class.push_str(" sel");
    }
    let _ = write!(out, "<li class=\"{class}\" data-id=\"n{}\"", id.index());
    if has_doc {
        out.push_str(" data-doc");
    }
    out.push_str("><div class=\"label\">");
    if !kids.is_empty() {
        out.push_str("<button class=\"exp\" type=\"button\" tabindex=\"-1\" aria-label=\"展開或收合\"></button>");
    }
    let name_class = match tree.task(id) {
        Some(task) => {
            // 推算父節點畫外框款。
            let derived = if tree.has_task_children(id) { " derived" } else { "" };
            let _ = write!(out, "<span class=\"check {}{derived}\" aria-label=\"{}\"></span>", task.key(), task.key());
            if task == TaskState::Done { "name done-text" } else { "name" }
        }
        None => "name",
    };
    let _ = write!(out, "<span class=\"{name_class}\">{}</span>", escape(tree.name(id)));
    if has_doc {
        out.push_str("<button class=\"doc-icon\" type=\"button\" tabindex=\"-1\" title=\"開啟文件 (Enter)\" aria-label=\"開啟文件\"></button>");
    }
    out.push_str("</div>");
    if !kids.is_empty() {
        out.push_str("<ul class=\"kids\">\n");
        for &child in kids {
            write_node(page, child, out);
        }
        out.push_str("</ul>");
    }
    out.push_str("</li>\n");
}

fn has_doc(page: &Page, id: NodeId) -> bool {
    page.tree.uid(id).is_some_and(|u| page.docs.contains_key(&u))
}

/// 文件放在 `<template>` 裡，點開時才複製進面板。
fn write_templates(page: &Page, out: &mut String) {
    for id in page.tree.descendants(ROOT) {
        if let Some(html) = page.tree.uid(id).and_then(|u| page.docs.get(&u)) {
            let _ = writeln!(out, "<template id=\"doc-n{}\">{html}</template>", id.index());
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(tree: &Tree, open: &[NodeId], selected: Option<NodeId>, docs: &HashMap<Uid, String>) -> String {
        let is_expanded = |n: NodeId| open.contains(&n);
        write(&Page { title: "圖", tree, is_expanded: &is_expanded, selected, docs })
    }

    #[test]
    fn names_and_title_are_escaped() {
        let mut t = Tree::new();
        t.add_path(&["<b>&\"x\""]);
        let docs = HashMap::new();
        let is_expanded = |_| false;
        let out = write(&Page { title: "</title><script>", tree: &t, is_expanded: &is_expanded, selected: None, docs: &docs });
        assert!(out.contains("<title>&lt;/title&gt;&lt;script&gt;</title>"));
        assert!(out.contains("<span class=\"name\">&lt;b&gt;&amp;&quot;x&quot;</span>"));
        assert!(!out.contains("<b>&"));
    }

    #[test]
    fn initial_open_and_selected_state_follow_the_app() {
        let mut t = Tree::new();
        let leaf = t.add_path(&["甲", "乙", "丙"]).unwrap();
        let b = t.parent(leaf).unwrap();
        let a = t.parent(b).unwrap();
        let collapsed = render(&t, &[], None, &HashMap::new());
        assert!(!collapsed.contains("branch open"));
        assert!(collapsed.contains(&format!("<li class=\"node branch\" data-id=\"n{}\"", a.index())));

        let out = render(&t, &[a], Some(b), &HashMap::new());
        assert!(out.contains(&format!("<li class=\"node branch open\" data-id=\"n{}\"", a.index())));
        assert!(out.contains(&format!("<li class=\"node branch sel\" data-id=\"n{}\"", b.index())));
        // 葉節點沒有展開鈕，也沒有 `ul.kids`。
        let leaf = format!("<li class=\"node\" data-id=\"n{}\"><div class=\"label\"><span class=\"name\">丙</span></div></li>", leaf.index());
        assert!(out.contains(&leaf), "{out}");
    }

    #[test]
    fn doc_template_only_for_nodes_with_docs() {
        let mut t = Tree::new();
        let leaf = t.add_path(&["有", "沒有"]).unwrap();
        let top = t.parent(leaf).unwrap();
        let docs = HashMap::from([(t.uid(top).unwrap(), "<p>內容</p>".to_string())]);
        let out = render(&t, &[], None, &docs);
        assert!(out.contains(&format!("<template id=\"doc-n{}\"><p>內容</p></template>", top.index())));
        assert_eq!(out.matches("<template").count(), 1);
        assert_eq!(out.matches("class=\"doc-icon\"").count(), 1);
        assert!(out.contains(" data-doc>"));
    }

    #[test]
    fn task_nodes_draw_checkboxes() {
        let mut t = Tree::new();
        let a = t.add_path(&["P", "A"]).unwrap();
        let n = t.add_path(&["P", "N"]).unwrap();
        t.set_task(a, Some(TaskState::Done));
        t.set_task(t.parent(a).unwrap(), Some(TaskState::Done));
        let out = render(&t, &[], None, &HashMap::new());
        assert!(out.contains("<span class=\"check done\" aria-label=\"done\"></span><span class=\"name done-text\">A</span>"), "{out}");
        assert!(out.contains("<span class=\"check done derived\""));
        assert_eq!(out.matches("class=\"check ").count(), 2);
        let _ = n;
    }

    #[test]
    fn page_is_self_contained() {
        let out = render(&Tree::new(), &[], None, &HashMap::new());
        assert!(out.starts_with("<!DOCTYPE html>"));
        assert!(out.contains("<meta charset=\"utf-8\">"));
        assert!(!out.contains("src=\"http") && !out.contains("href=\"http"));
    }

    /// 開發用：把一份有代表性的頁面寫到 `MINDMAP_HTML_SAMPLE` 指的路徑，用瀏覽器開來看。
    #[test]
    #[ignore]
    fn write_sample() {
        let Ok(path) = std::env::var("MINDMAP_HTML_SAMPLE") else { return };
        let mut t = Tree::new();
        let x_axis = t.add_path(&["設備", "馬達", "X 軸"]).unwrap();
        t.add_path(&["設備", "馬達", "Y 軸"]);
        t.add_path(&["設備", "馬達", "Z 軸", "原點回歸"]);
        let info = t.add_path(&["設備", "資訊"]).unwrap();
        t.add_path(&["設備", "感測器", "溫度"]);
        t.add_path(&["設備", "感測器", "壓力"]);
        t.add_path(&["流程", "初始化", "載入設定"]);
        t.add_path(&["流程", "初始化", "連線 <PLC> & \"IO\""]);
        t.add_path(&["流程", "執行"]);
        t.add_path(&["一個名稱特別長特別長特別長特別長特別長特別長特別長特別長特別長特別長的節點，用來看換行"]);
        let motor = t.parent(x_axis).unwrap();
        let device = t.parent(motor).unwrap();
        let (u_motor, u_info) = (t.uid(motor).unwrap(), t.uid(info).unwrap());

        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='60'><rect width='120' height='60' rx='8' fill='#cfe3ff'/><text x='60' y='36' text-anchor='middle' font-size='16'>內嵌圖片</text></svg>";
        let data = format!("data:image/svg+xml;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, svg));
        let motor_md = "# 馬達\n\n控制 **X / Y / Z** 三軸，詳見 [維基](https://example.com)。\n\n```mermaid\nflowchart LR\n  A[開始] --> B{原點?}\n  B -- 是 --> C[運轉]\n  B -- 否 --> D[回歸原點]\n  D --> C\n```\n\n| 軸 | 行程 (mm) | 備註 |\n|---|---:|---|\n| X | 300 | 線性馬達 |\n| Y | 200 | 伺服 |\n\n```rust\nfn home(axis: &mut Axis) -> Result<(), Error> {\n    axis.move_to(0.0)?;\n    Ok(())\n}\n```\n\n> 注意：回歸原點前請先確認安全門。\n\n- [x] 接線\n- [ ] 校正\n\n![示意](diagram.svg)\n";
        let info_md = "# 資訊\n\n行內程式碼 `Info.Version`，以及一張圖：\n\n1. 第一步\n2. 第二步\n";
        let docs = HashMap::from([
            (u_motor, markdown::to_html(motor_md, &mut |p| (p == "diagram.svg").then(|| data.clone()))),
            (u_info, markdown::to_html(info_md, &mut |_| None)),
        ]);
        let open = [device, motor, t.children(ROOT)[1]];
        let is_expanded = |n: NodeId| open.contains(&n);
        let page = Page { title: "示範心智圖", tree: &t, is_expanded: &is_expanded, selected: Some(motor), docs: &docs };
        std::fs::write(path, write(&page)).unwrap();
    }
}
