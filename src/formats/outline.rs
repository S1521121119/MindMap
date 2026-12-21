//! 大綱：一行一個節點，用行首縮排表示層級；寫出時用 Tab、每行 CRLF。

use crate::formats::Warnings;
use crate::tree::{NodeId, ROOT, Tree, normalize_name};

/// 行首縮排的寬度：Tab 算 4、空白算 1。
fn indent_width(line: &str) -> usize {
    line.chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// 解析大綱文字。縮排只看相對深淺：比上一行深就是它的子節點，退回到哪一層就接在那一層。
pub fn parse(text: &str) -> (Tree, Warnings) {
    let mut tree = Tree::new();
    let mut warnings = Warnings::default();
    // 目前這條路徑上每一層的（縮排寬度，名稱）；None 表示該行被跳過，它的子孫也跳過。
    let mut stack: Vec<(usize, Option<String>)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let name = normalize_name(line);
        if name.is_empty() {
            continue;
        }
        let width = indent_width(line);
        while stack.last().is_some_and(|(w, _)| *w >= width) {
            stack.pop();
        }
        let parent_ok = stack.iter().all(|(_, n)| n.is_some());
        let ok = parent_ok && !name.contains('|');
        if parent_ok && !ok {
            warnings.push(format!(
                "第 {} 行：名稱 '{}' 含有 '|'，這一行與它底下的項目已略過。",
                i + 1,
                name
            ));
        }
        stack.push((width, ok.then_some(name)));
        if ok {
            let path: Vec<&str> = stack.iter().filter_map(|(_, n)| n.as_deref()).collect();
            tree.add_path(&path);
        }
    }
    (tree, warnings)
}

pub fn write(tree: &Tree) -> String {
    let mut out = String::new();
    write_children(tree, ROOT, 0, &mut out);
    out
}

fn write_children(tree: &Tree, id: NodeId, depth: usize, out: &mut String) {
    for &c in tree.children(id) {
        out.extend(std::iter::repeat_n('\t', depth));
        out.push_str(tree.name(c));
        out.push_str("\r\n");
        write_children(tree, c, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(tree: &Tree, id: NodeId) -> String {
        let kids: Vec<String> = tree.children(id).iter().map(|&c| shape(tree, c)).collect();
        let name = tree.name(id);
        if kids.is_empty() {
            name.to_string()
        } else {
            format!("{name}({})", kids.join(","))
        }
    }

    #[test]
    fn writes_tabs_and_roundtrips() {
        let mut t = Tree::new();
        t.add_path(&["專案", "需求", "訪談"]);
        t.add_path(&["專案", "開發"]);
        t.add_path(&["其他"]);
        let text = write(&t);
        assert_eq!(text, "專案\r\n\t需求\r\n\t\t訪談\r\n\t開發\r\n其他\r\n");
        let (back, w) = parse(&text);
        assert!(w.is_empty());
        assert_eq!(shape(&back, ROOT), shape(&t, ROOT));
        assert_eq!(write(&Tree::new()), "");
    }

    #[test]
    fn spaces_blank_lines_and_uneven_dedent() {
        let text = "A\n  B\n\n    C\n   D\n E\nF\n";
        let (tree, w) = parse(text);
        assert!(w.is_empty());
        assert_eq!(shape(&tree, ROOT), "(A(B(C,D),E),F)");
    }

    #[test]
    fn pipe_skips_line_and_its_children() {
        let (tree, w) = parse("A\n\tB|C\n\t\tD\n\tE\n");
        assert_eq!(shape(&tree, ROOT), "(A(E))");
        assert_eq!(w.list().len(), 1);
        assert!(w.list()[0].starts_with("第 2 行"));
    }
}
