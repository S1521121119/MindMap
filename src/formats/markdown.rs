//! 匯出 Markdown（§5.6）：上方是整棵樹的大綱，下方依序是各節點文件的內容。
//! 節點的階層只出現在大綱，不變成標題，所以不會和文件自己的標題混在一起。

use std::collections::HashMap;
use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::formats::html::markdown::is_local;
use crate::tree::{NodeId, ROOT, TaskState, Tree, Uid};

/// 文件裡最大的標題變成第幾級：`#` 是檔名、`##` 是節點。
const DOC_HEADING: usize = 3;

/// `docs` 是節點文件的內容；`link` 把文件裡的本機路徑（相對於文件資料夾）換成匯出後的路徑。
pub fn write(
    title: &str,
    tree: &Tree,
    docs: &HashMap<Uid, String>,
    link: &dyn Fn(&str) -> String,
) -> String {
    let with_docs: Vec<(NodeId, &String)> = tree
        .descendants(ROOT)
        .into_iter()
        .filter_map(|n| Some((n, docs.get(&tree.uid(n)?)?)))
        .collect();
    let numbers: HashMap<NodeId, usize> = with_docs
        .iter()
        .enumerate()
        .map(|(i, &(n, _))| (n, i + 1))
        .collect();
    let mut out = format!("# {}\n\n", escape(title));
    write_outline(tree, ROOT, 0, &numbers, &mut out);
    for (i, (n, text)) in with_docs.iter().enumerate() {
        let number = i + 1;
        let path: Vec<String> = tree.path_names(*n).iter().map(|s| escape(s)).collect();
        out.push_str(&format!(
            "\n---\n\n<a id=\"doc-{number}\"></a>\n\n## {}\n",
            path.join(" > ")
        ));
        let body = adapt(text, tree.name(*n), number, link);
        // 只去掉前後的空行：第一行的縮排可能是程式碼區塊。
        let body = body.trim_end().trim_start_matches(['\n', '\r']);
        if !body.is_empty() {
            out.push_str(&format!("\n{body}\n"));
        }
    }
    out.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn write_outline(
    tree: &Tree,
    id: NodeId,
    depth: usize,
    numbers: &HashMap<NodeId, usize>,
    out: &mut String,
) {
    for &c in tree.children(id) {
        let mark = match tree.task(c) {
            None => "",
            Some(TaskState::ToDo) => "[ ] ",
            Some(TaskState::OnGoing) => "[-] ",
            Some(TaskState::Done) => "[x] ",
        };
        let name = escape(tree.name(c));
        out.push_str(&"  ".repeat(depth));
        match numbers.get(&c) {
            Some(i) => out.push_str(&format!("- {mark}[{name}](#doc-{i})\n")),
            None => out.push_str(&format!("- {mark}{name}\n")),
        }
        write_outline(tree, c, depth + 1, numbers, out);
    }
}

/// 節點名稱當成純文字：只在會被當成 Markdown 語法的地方加反斜線，`SET_FLAG`、`R&D` 保持原樣。
fn escape(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::with_capacity(name.len());
    let digits = chars.iter().take_while(|c| c.is_ascii_digit()).count();
    for (i, &c) in chars.iter().enumerate() {
        let word = |j: Option<usize>| {
            j.and_then(|j| chars.get(j))
                .is_some_and(|c| c.is_alphanumeric())
        };
        let special = match c {
            '\\' | '`' | '*' | '[' | ']' | '<' | '~' => true,
            '_' => !(word(i.checked_sub(1)) && word(Some(i + 1))),
            // `&amp;` 這種寫法會被當成字元。
            '&' => {
                let rest = &chars[i + 1..];
                let len = rest
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == '#')
                    .count();
                len > 0 && rest.get(len) == Some(&';')
            }
            // 開頭會變成標題、引言或清單的符號。
            '#' | '>' | '+' | '-' | '=' => i == 0,
            '.' | ')' => digits > 0 && i == digits,
            _ => false,
        };
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// 調整一份文件，讓它能和別的文件接在一起；沒有要改的地方保持原文。
///
/// - 標題整份一起降級，最大的變成 [`DOC_HEADING`]，最多到第 6 級。
/// - 第一個標題和節點名稱相同時拿掉（新文件預設就有，和上面的節點標題重複）。
/// - 本機路徑換成匯出後的路徑；參考式連結改成行內，註腳加上編號，免得和別的文件同名。
/// - 沒有結尾的程式碼區塊補上結尾，免得吃掉後面的內容。
fn adapt(text: &str, name: &str, number: usize, link: &dyn Fn(&str) -> String) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(text, options);
    let mut edits: Vec<(Range<usize>, String)> = parser
        .reference_definitions()
        .iter()
        .map(|(_, def)| (def.span.clone(), String::new()))
        .collect();
    let mut headings: Vec<(usize, Range<usize>)> = Vec::new();
    // 第一個區塊是標題時，收集它的文字。
    let mut first: Option<String> = None;
    let mut in_first = false;
    let mut tail = String::new();
    for (i, (event, range)) in parser.into_offset_iter().enumerate() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                headings.push((level as usize, range));
                if i == 0 {
                    in_first = true;
                    first = Some(String::new());
                }
            }
            Event::End(TagEnd::Heading(_)) => in_first = false,
            Event::Text(t) | Event::Code(t) if in_first => {
                if let Some(f) = first.as_mut() {
                    f.push_str(&t);
                }
            }
            Event::Start(
                Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    ..
                }
                | Tag::Image {
                    link_type,
                    dest_url,
                    title,
                    ..
                },
            ) => {
                let dest = if is_local(&dest_url) {
                    link(&dest_url)
                } else {
                    dest_url.to_string()
                };
                edits.extend(link_edit(text, range, link_type, &dest_url, &dest, &title));
            }
            Event::FootnoteReference(label) | Event::Start(Tag::FootnoteDefinition(label)) => {
                let old = format!("[^{label}]");
                if let Some(at) = text[range.clone()].find(&old) {
                    let start = range.start + at + 2;
                    edits.push((start..start, format!("{number}-")));
                }
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_)))
                if text[range.end..].trim().is_empty() =>
            {
                tail = missing_fence(&text[range]);
            }
            _ => {}
        }
    }
    if first.is_some_and(|f| f.trim() == name) {
        let (_, range) = headings.remove(0);
        edits.push((range, String::new()));
    }
    let top = headings.iter().map(|h| h.0).min().unwrap_or(1);
    for (level, range) in headings {
        let level = (level - top + DOC_HEADING).min(6);
        heading_edits(text, range, &"#".repeat(level), &mut edits);
    }

    // 起點相同時範圍大的先套用，它裡面的修改就略過。
    edits.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (range, new) in edits {
        if range.start < pos {
            continue;
        }
        out.push_str(&text[pos..range.start]);
        out.push_str(&new);
        pos = range.end;
    }
    out.push_str(&text[pos..]);
    out.push_str(&tail);
    out
}

/// 標題換成 `marks`；底線式標題（下一行是 `===` 或 `---`）改成 `#` 的寫法。
fn heading_edits(
    text: &str,
    range: Range<usize>,
    marks: &str,
    edits: &mut Vec<(Range<usize>, String)>,
) {
    let raw = &text[range.clone()];
    let start = range.start + raw.len() - raw.trim_start_matches(' ').len();
    let end = range.start + raw.trim_end().len();
    let body = &text[start..end];
    let hashes = body.bytes().take_while(|&b| b == b'#').count();
    let atx = (1..=6).contains(&hashes)
        && body[hashes..]
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace());
    if atx {
        edits.push((start..start + hashes, marks.to_string()));
        return;
    }
    edits.push((start..start, format!("{marks} ")));
    let Some(underline) = body.rfind('\n') else {
        return;
    };
    edits.push((start + underline..end, String::new()));
    // 標題本身有好幾行時接成一行。
    for (i, _) in body[..underline].match_indices('\n') {
        let rest = &body[i + 1..underline];
        let skip = rest.len() - rest.trim_start_matches([' ', '\t', '>']).len();
        edits.push((start + i..start + i + 1 + skip, " ".into()));
    }
}

/// 連結或圖片的修改：行內的只換路徑，參考式的改成行內。
fn link_edit(
    text: &str,
    range: Range<usize>,
    kind: LinkType,
    old: &str,
    new: &str,
    title: &str,
) -> Option<(Range<usize>, String)> {
    let raw = &text[range.clone()];
    let inline = || {
        if title.is_empty() {
            format!("({new})")
        } else {
            let title = title.replace('\\', "\\\\").replace('"', "\\\"");
            format!("({new} \"{title}\")")
        }
    };
    match kind {
        LinkType::Inline if old != new => {
            let open = raw.rfind("](")? + 2;
            let open = open + raw[open..].len() - raw[open..].trim_start().len();
            let rest = &raw[open..];
            let len = if rest.starts_with('<') {
                rest.find('>')? + 1
            } else {
                let mut depth = 0;
                rest.find(|c: char| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    c.is_whitespace() || depth < 0
                })?
            };
            let start = range.start + open;
            Some((start..start + len, new.to_string()))
        }
        LinkType::Reference => {
            let at = range.start + raw.rfind("][")? + 1;
            Some((at..range.end, inline()))
        }
        // 解析器回報的範圍不一定包含後面的 `[]`。
        LinkType::Collapsed => {
            let start = if raw.ends_with("[]") {
                range.end - 2
            } else {
                range.end
            };
            let end = if text[start..].starts_with("[]") {
                start + 2
            } else {
                start
            };
            Some((start..end, inline()))
        }
        LinkType::Shortcut => Some((range.end..range.end, inline())),
        _ => None,
    }
}

/// 程式碼區塊沒有結尾時，回傳要補的結尾。
fn missing_fence(block: &str) -> String {
    let block = block.trim_start();
    let Some(mark) = block.chars().next() else {
        return String::new();
    };
    let count = block.chars().take_while(|&c| c == mark).count();
    let closed = block.trim_end().lines().skip(1).last().is_some_and(|l| {
        let l = l.trim_start_matches([' ', '>']).trim_end();
        l.chars().count() >= count && l.chars().all(|c| c == mark)
    });
    if closed {
        String::new()
    } else {
        format!("\n{}", mark.to_string().repeat(count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapted(text: &str) -> String {
        adapt(text, "Node", 2, &|p| format!("new/{p}"))
    }

    #[test]
    fn outline_on_top_then_flat_sections() {
        let mut t = Tree::new();
        let on = t.add_path(&["Root", "Start", "PowerOn"]).unwrap();
        let last = t.add_path(&["Root", "Last"]).unwrap();
        let start = t.parent(on).unwrap();
        t.set_task(on, Some(TaskState::Done));
        t.set_task(last, Some(TaskState::OnGoing));
        let docs = HashMap::from([
            (t.uid(start).unwrap(), "# Start\n\nhello\n".to_string()),
            (
                t.uid(on).unwrap(),
                "# Steps\n\n## One\n\n### Deep".to_string(),
            ),
        ]);
        let text = write("My map", &t, &docs, &|p| p.to_string());
        assert!(text.split("\r\n").all(|l| !l.contains('\n')));
        assert_eq!(
            text.replace("\r\n", "\n"),
            "# My map\n\n\
             - Root\n  - [Start](#doc-1)\n    - [x] [PowerOn](#doc-2)\n  - [-] Last\n\
             \n---\n\n<a id=\"doc-1\"></a>\n\n## Root > Start\n\nhello\n\
             \n---\n\n<a id=\"doc-2\"></a>\n\n## Root > Start > PowerOn\n\n### Steps\n\n#### One\n\n##### Deep\n"
        );
    }

    #[test]
    fn names_are_plain_text() {
        assert_eq!(escape("SET_FLAG R&D a-b 1.5V"), "SET_FLAG R&D a-b 1.5V");
        assert_eq!(escape("*a* [b] <c> _d_"), "\\*a\\* \\[b\\] \\<c> \\_d\\_");
        assert_eq!(escape("# x"), "\\# x");
        assert_eq!(escape("1. x"), "1\\. x");
        assert_eq!(escape("&amp;"), "\\&amp;");
    }

    #[test]
    fn headings_shift_together() {
        // 最大的是第 2 級：變成第 3 級，其餘跟著；超過第 6 級的停在第 6 級。
        assert_eq!(
            adapted("## a\n\n### b\n\n###### c\n"),
            "### a\n\n#### b\n\n###### c\n"
        );
        // 程式碼區塊裡的 # 不動。
        assert_eq!(
            adapted("# a\n\n```sh\n# not a heading\n```\n"),
            "### a\n\n```sh\n# not a heading\n```\n"
        );
        // 底線式標題。
        assert_eq!(
            adapted("a\nb\n===\n\nc\n---\n\nd"),
            "### a b\n\n#### c\n\nd"
        );
        // 和節點同名的第一個標題拿掉，其餘的重新起算。
        assert_eq!(adapted("# Node\n\ntext\n\n## a\n").trim(), "text\n\n### a");
        assert_eq!(adapted("text\n\n# Node\n"), "text\n\n### Node\n");
    }

    #[test]
    fn local_links_are_rewritten() {
        assert_eq!(
            adapted("![x](img/a.png \"t\") [y](<a b.txt>) [z](https://e.com) [w](#top)"),
            "![x](new/img/a.png \"t\") [y](new/a b.txt) [z](https://e.com) [w](#top)"
        );
        assert_eq!(
            adapted("[![x](a_(1).png)](b.html)"),
            "[![x](new/a_(1).png)](new/b.html)"
        );
        assert_eq!(adapted("`![x](a.png)`"), "`![x](a.png)`");
    }

    #[test]
    fn references_and_footnotes_do_not_collide() {
        let out = adapted("[a][1] [1][] [1] ![p][1] n[^x]\n\n[1]: a.png \"T\"\n\n[^x]: note\n");
        assert!(
            out.starts_with(
                "[a](new/a.png \"T\") [1](new/a.png \"T\") [1](new/a.png \"T\") ![p](new/a.png \"T\") n[^2-x]\n"
            ),
            "{out}"
        );
        assert!(
            !out.contains("[1]:") && out.contains("[^2-x]: note"),
            "{out}"
        );
    }

    #[test]
    fn open_code_block_is_closed() {
        assert_eq!(adapted("````\ncode\n```"), "````\ncode\n```\n````");
        assert_eq!(adapted("~~~\ncode\n~~~\n"), "~~~\ncode\n~~~\n");
        assert_eq!(adapted("```"), "```\n```");
    }
}
