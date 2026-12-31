//! CSV 讀取（`|` 笛卡兒積展開，§5.1）與 Expanded 寫出（§5.2）。

use crate::formats::Warnings;
use crate::tree::{NodeId, ROOT, Tree, normalize_name};

/// 展開路徑數上限（單列與整份都用它，§12 D8）。
pub const MAX_PATHS: usize = 65_535;

struct Row {
    line: usize,
    cells: Vec<String>,
}

/// 寬鬆版 RFC 4180；每列記住從原文第幾行開始。
fn split_rows(text: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut line = 1;
    let mut row_line = 1;
    let mut chars = text.chars().peekable();

    let mut finish_row = |cells: &mut Vec<String>, cell: &mut String, row_line: usize| {
        cells.push(std::mem::take(cell));
        let trimmed: Vec<String> = cells.drain(..).map(|c| c.trim().to_string()).collect();
        if trimmed.iter().any(|c| !c.is_empty()) {
            rows.push(Row {
                line: row_line,
                cells: trimmed,
            });
        }
    };

    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    cell.push('"');
                }
                '"' => quoted = false,
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        cell.push('\r');
                        cell.push('\n');
                    } else {
                        cell.push('\r');
                    }
                    line += 1;
                }
                '\n' => {
                    cell.push('\n');
                    line += 1;
                }
                _ => cell.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => cells.push(std::mem::take(&mut cell)),
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                finish_row(&mut cells, &mut cell, row_line);
                line += 1;
                row_line = line;
            }
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !cells.is_empty() {
        finish_row(&mut cells, &mut cell, row_line);
    }
    rows
}

/// 依 BOM 判斷編碼，沒有 BOM 時當 UTF-8。
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|p| {
                if le {
                    u16::from_le_bytes([p[0], p[1]])
                } else {
                    u16::from_be_bytes([p[0], p[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// 解析 CSV 文字。`warn_header` 只在開檔時為 true。
pub fn parse(text: &str, warn_header: bool) -> (Tree, Warnings) {
    let mut warnings = Warnings::default();
    let mut rows = split_rows(text);
    if let Some(first) = rows.first() {
        let head = first.cells.first().map(String::as_str).unwrap_or("");
        if head.eq_ignore_ascii_case("Level1") {
            rows.remove(0);
        } else if warn_header {
            warnings.push(format!(
                "第一列不是表頭（預期 'Level1'，實際 '{head}'），已當成資料處理。"
            ));
        }
    }

    let mut tree = Tree::new();
    let mut total = 0usize;
    'rows: for row in &rows {
        // 第三步：每格切 `|` 並正規化。
        let mut options: Vec<Vec<String>> = Vec::with_capacity(row.cells.len());
        for (col, cell) in row.cells.iter().enumerate() {
            if cell.is_empty() {
                options.push(vec![String::new()]);
                continue;
            }
            let parts: Vec<String> = cell.split('|').map(normalize_name).collect();
            if parts.iter().any(String::is_empty) {
                warnings.push(format!(
                    "第 {} 列：第 {} 欄 '{}' 的 '|' 用法有誤（'|' 不可連續、不可放在頭尾、每一段都不可為空），整列已跳過。",
                    row.line,
                    col + 1,
                    cell
                ));
                continue 'rows;
            }
            options.push(parts);
        }
        let count = options
            .iter()
            .try_fold(1usize, |acc, o| acc.checked_mul(o.len()));
        let count = match count {
            Some(c) if c <= MAX_PATHS => c,
            other => {
                let shown = other.map_or_else(|| "超過上限".to_string(), |c| c.to_string());
                warnings.push(format!(
                    "第 {} 列：展開後有 {} 條路徑，超過上限 {}，整列已跳過。",
                    row.line, shown, MAX_PATHS
                ));
                continue;
            }
        };
        total += count;
        if total > MAX_PATHS {
            let mut w = Warnings::default();
            w.push(format!(
                "展開後的路徑總數超過上限 {}（處理到第 {} 列），已放棄整份內容。",
                MAX_PATHS, row.line
            ));
            // 保留之前的警告，再加上這一則。
            warnings.extend(w);
            return (Tree::new(), warnings);
        }

        // 第四步：越右邊的格子變化越快。
        let mut index = vec![0usize; options.len()];
        for _ in 0..count {
            let mut path: Vec<&str> = Vec::new();
            let mut gap_level = None;
            for (col, opts) in options.iter().enumerate() {
                let name = opts[index[col]].as_str();
                if name.is_empty() {
                    if gap_level.is_none() {
                        gap_level = Some(col + 1);
                    }
                } else if gap_level.is_none() {
                    path.push(name);
                } else if let Some(level) = gap_level {
                    warnings.push(format!(
                        "第 {} 列：第 {} 層是空的，但後面還有資料；空欄之後的欄位已略過。",
                        row.line, level
                    ));
                    break;
                }
            }
            if !path.is_empty() {
                tree.add_path(&path);
            }
            for col in (0..options.len()).rev() {
                index[col] += 1;
                if index[col] < options[col].len() {
                    break;
                }
                index[col] = 0;
            }
        }
    }
    (tree, warnings)
}

fn escape(cell: &str, delimiter: char) -> String {
    let cell = cell.trim();
    if cell.contains([delimiter, '\n', '\r', '"']) {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

/// Expanded 寫法的表格：第一列是表頭，之後每個葉節點一列，每列欄數相同。葉節點超過上限時回報錯誤。
pub fn table(tree: &Tree) -> Result<Vec<Vec<String>>, String> {
    let leaves = tree.leaves();
    if leaves.len() > MAX_PATHS {
        return Err(format!(
            "葉節點有 {} 個，超過 CSV 的上限 {}，無法寫出。",
            leaves.len(),
            MAX_PATHS
        ));
    }
    let width = tree.height().max(1);
    let mut rows = vec![(1..=width).map(|i| format!("Level{i}")).collect()];
    for leaf in leaves {
        let mut row: Vec<String> = tree
            .path_names(leaf)
            .iter()
            .map(|n| n.to_string())
            .collect();
        row.resize(width, String::new());
        rows.push(row);
    }
    Ok(rows)
}

/// 表格的文字（不含 BOM），以 `delimiter`（`,` 或 Tab）分隔。
pub fn join(rows: &[Vec<String>], delimiter: char) -> String {
    let mut out = String::new();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push(delimiter);
            }
            out.push_str(&escape(cell, delimiter));
        }
        out.push_str("\r\n");
    }
    out
}

/// Expanded 寫法的 CSV 文字（不含 BOM）。
pub fn write(tree: &Tree) -> Result<String, String> {
    Ok(join(&table(tree)?, ','))
}

/// 把每個節點的路徑（不含子孫）加進一棵新樹（複製路徑，§5.4）。
pub fn paths_tree(tree: &Tree, nodes: &[NodeId]) -> Tree {
    let mut out = Tree::new();
    for &n in nodes {
        if n != ROOT {
            out.add_path(&tree.path_names(n));
        }
    }
    out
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
    fn expands_cartesian_product() {
        let text = "Level1,Level2,Level3,Level4\nSystem,Reboot|Shutdown,,\nSystem,Info,Version|Uptime|Memory,\nMotor,Axis X|Axis Y|Axis Z,Jog,Forward|Backward\n";
        let (tree, w) = parse(text, true);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(
            shape(&tree, ROOT),
            "(System(Reboot,Shutdown,Info(Version,Uptime,Memory)),Motor(Axis X(Jog(Forward,Backward)),Axis Y(Jog(Forward,Backward)),Axis Z(Jog(Forward,Backward))))"
        );
    }

    #[test]
    fn gap_and_pipe_errors_warn() {
        let (tree, w) = parse("A,,C", false);
        assert_eq!(shape(&tree, ROOT), "(A)");
        assert!(w.list()[0].contains("第 2 層是空的"));
        let (tree, w) = parse("X\nA,B||C", false);
        assert_eq!(shape(&tree, ROOT), "(X)");
        assert!(w.list()[0].contains("第 2 列"), "{w:?}");
    }

    #[test]
    fn header_is_case_insensitive_and_warns_otherwise() {
        let (tree, w) = parse("level1,Level2\nA,B", true);
        assert!(w.is_empty());
        assert_eq!(tree.node_count(), 2);
        let (_, w) = parse("A,B", true);
        assert_eq!(w.list().len(), 1);
    }

    #[test]
    fn row_limit_and_total_limit() {
        let many: Vec<String> = (0..300).map(|i| format!("n{i}")).collect();
        let cell = many.join("|");
        let (tree, w) = parse(&format!("{cell},{cell}\nok"), false);
        assert_eq!(shape(&tree, ROOT), "(ok)");
        assert!(w.list()[0].contains("90000"));
        let half: Vec<String> = (0..200).map(|i| format!("m{i}")).collect();
        let h = half.join("|");
        let (tree, w) = parse(&format!("{h},{h}\n{h},{h}\n"), false);
        assert!(tree.is_empty());
        assert!(w.list().last().unwrap().contains("已放棄整份內容"));
    }

    #[test]
    fn quoted_newline_keeps_line_numbers() {
        let (tree, w) = parse("\"A\nB\",C\n\nX,,Z", false);
        assert_eq!(shape(&tree, ROOT), "(A B(C),X)");
        assert!(w.list()[0].starts_with("第 4 列"), "{w:?}");
    }

    #[test]
    fn table_joins_with_comma_or_tab() {
        let mut t = Tree::new();
        t.add_path(&["a,b", "say \"hi\""]);
        t.add_path(&["c"]);
        let rows = table(&t).unwrap();
        assert_eq!(
            rows,
            [["Level1", "Level2"], ["a,b", "say \"hi\""], ["c", ""]]
        );
        assert_eq!(
            join(&rows, ','),
            "Level1,Level2\r\n\"a,b\",\"say \"\"hi\"\"\"\r\nc,\r\n"
        );
        // 逗號在 Tab 分隔時不必加引號，Tab 才要。
        assert_eq!(
            join(&rows, '\t'),
            "Level1\tLevel2\r\na,b\t\"say \"\"hi\"\"\"\r\nc\t\r\n"
        );
        assert_eq!(join(&[vec!["x\ty".into()]], '\t'), "\"x\ty\"\r\n");
    }

    #[test]
    fn write_roundtrip_with_escaping() {
        let mut t = Tree::new();
        t.add_path(&["a,b", "say \"hi\""]);
        t.add_path(&["a,b", "c", "d"]);
        t.add_path(&["e"]);
        let text = write(&t).unwrap();
        assert!(text.lines().all(|l| l.split(',').count() >= 1));
        assert!(text.ends_with("\r\n"));
        assert!(text.starts_with("Level1,Level2,Level3\r\n"));
        let (back, w) = parse(&text, true);
        assert!(w.is_empty());
        assert_eq!(shape(&back, ROOT), shape(&t, ROOT));
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(write(&t).unwrap().as_bytes());
        assert_eq!(decode(&bytes), text);
    }

    #[test]
    fn empty_tree_writes_header_only() {
        assert_eq!(write(&Tree::new()).unwrap(), "Level1\r\n");
    }
}
