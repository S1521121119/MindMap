//! 貼上純文字（§5.4）：把剪貼簿上的文字當成樹。
//! 第一格是 `Level1` 表頭時當成 CSV，其他都當成大綱，另外認得樹狀圖的連接線與清單符號。

use crate::formats::{Warnings, csv, outline};
use crate::tree::Tree;

pub fn parse(text: &str) -> (Tree, Warnings) {
    if has_csv_header(text) {
        return csv::parse(text, false);
    }
    // 一行對一行，警告裡的行號才會和原文一致。
    let lines: Vec<String> = text.lines().map(plain_line).collect();
    outline::parse(&lines.join("\n"))
}

fn is_indent(c: char) -> bool {
    c.is_whitespace() || matches!(c, '│' | '├' | '└' | '─')
}

/// 沒有表頭就不猜：一般句子也會有逗號。
/// 表頭只有一欄時，後面有縮排就是大綱，只是第一個節點剛好叫 `Level1`。
fn has_csv_header(text: &str) -> bool {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("");
    let cell = first.split(',').next().unwrap_or("");
    cell.trim().trim_matches('"').eq_ignore_ascii_case("Level1")
        && (first.contains(',') || !lines.any(|l| l.starts_with(is_indent)))
}

/// 行首的連接線換成等寬的空白，再拿掉清單符號；縮排保留。
fn plain_line(line: &str) -> String {
    let body = line.trim_start_matches(is_indent);
    let mut out: String = line[..line.len() - body.len()]
        .chars()
        .map(|c| if c.is_whitespace() { c } else { ' ' })
        .collect();
    let name = ["- ", "* ", "+ "]
        .iter()
        .find_map(|m| body.strip_prefix(m))
        .unwrap_or(body);
    out.push_str(name);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::tree_text;

    fn outline_of(text: &str) -> String {
        let (tree, w) = parse(text);
        assert!(w.is_empty(), "{}", w.joined());
        outline::write(&tree)
    }

    #[test]
    fn indented_text_and_lists() {
        let want = "A\r\n\tB\r\n\t\tC\r\n\tD\r\nE\r\n";
        assert_eq!(outline_of("A\n\tB\n\t\tC\n\tD\nE"), want);
        assert_eq!(outline_of("A\r\n  B\r\n    C\r\n  D\r\nE\r\n"), want);
        assert_eq!(outline_of("- A\n  * B\n    + C\n  - D\n- E\n"), want);
        // 符號後面沒有空白就是名稱的一部分。
        assert_eq!(outline_of("-5 度\n"), "-5 度\r\n");
    }

    #[test]
    fn tree_drawing_keeps_levels() {
        let mut t = Tree::new();
        t.add_path(&["Device", "Motor", "Axis X", "Home"]);
        t.add_path(&["Device", "Info", "Name"]);
        t.add_path(&["Other"]);
        assert_eq!(outline_of(&tree_text::write(&t)), outline::write(&t));
        // `tree` 指令的寬度與不斷行空白。
        assert_eq!(
            outline_of("src\n├── app\n│\u{a0}\u{a0} └── a.rs\n└── b.rs\n"),
            "src\r\n\tapp\r\n\t\ta.rs\r\n\tb.rs\r\n"
        );
    }

    #[test]
    fn csv_needs_header() {
        assert_eq!(
            outline_of("Level1,Level2\r\nA,B\r\nA,C\r\n"),
            "A\r\n\tB\r\n\tC\r\n"
        );
        assert_eq!(outline_of("買牛奶,雞蛋\n"), "買牛奶,雞蛋\r\n");
        // 單欄：「複製(路徑)」第一層節點的結果。
        assert_eq!(outline_of("Level1\r\nRoot\r\n"), "Root\r\n");
    }

    #[test]
    fn node_named_level1_is_not_a_header() {
        assert_eq!(
            outline_of("Level1\n\tLevel2\n\t\tLevel3"),
            "Level1\r\n\tLevel2\r\n\t\tLevel3\r\n"
        );
        assert_eq!(outline_of("Level1\n├─ A\n"), "Level1\r\n\tA\r\n");
    }

    #[test]
    fn warnings_keep_line_numbers_and_blank_is_empty() {
        let (tree, w) = parse("A\n\n├─ B|C\n└─ D\n");
        assert_eq!(outline::write(&tree), "A\r\n\tD\r\n");
        assert!(w.list()[0].starts_with("第 3 行"));
        assert!(parse(" \r\n\t\n").0.is_empty());
    }
}
