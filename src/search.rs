//! 搜尋的比對規則（§8.8），不含畫面。

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use regex::{Regex, RegexBuilder};

use crate::tree::{NodeId, ROOT, Tree, Uid};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    pub case: bool,
    pub regex: bool,
    /// 連節點文件的內容一起找。
    pub docs: bool,
}

/// 編譯搜尋文字；空字串是 `Ok(None)`，規則運算式寫錯時回傳原因。
pub fn compile(text: &str, o: Options) -> Result<Option<Regex>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let pattern = if o.regex {
        text.to_string()
    } else {
        regex::escape(text)
    };
    match RegexBuilder::new(&pattern)
        .case_insensitive(!o.case)
        .build()
    {
        Ok(r) => Ok(Some(r)),
        // 訊息有好幾行（原文與位置），最後一行才是原因。
        Err(e) => {
            let e = e.to_string();
            let reason = e.lines().last().unwrap_or_default().trim();
            Err(reason.strip_prefix("error: ").unwrap_or(reason).to_string())
        }
    }
}

/// 符合的範圍（位元組）；長度是 0 的不算，例如 `x*` 比對到的空字串。
pub fn matches(re: &Regex, text: &str) -> Vec<Range<usize>> {
    re.find_iter(text)
        .map(|m| m.range())
        .filter(|r| !r.is_empty())
        .collect()
}

/// 取代所有符合的文字。使用規則運算式時 `with` 裡的 `$1`、`${name}` 是群組，否則照原文。
pub fn replace(re: &Regex, text: &str, with: &str, regex: bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    for c in re.captures_iter(text) {
        let m = c.get_match();
        if m.is_empty() {
            continue;
        }
        out.push_str(&text[at..m.start()]);
        if regex {
            c.expand(with, &mut out);
        } else {
            out.push_str(with);
        }
        at = m.end();
    }
    out.push_str(&text[at..]);
    out
}

/// 取代整份文件；和 [`doc_matches`] 一樣一行一行做，換行不變。
pub fn replace_doc(re: &Regex, text: &str, with: &str, regex: bool) -> String {
    text.split_inclusive('\n')
        .map(|raw| {
            let line = raw.trim_end_matches(['\n', '\r']);
            replace(re, line, with, regex) + &raw[line.len()..]
        })
        .collect()
}

/// 清單上一行最多顯示幾個字；第一個符合的地方前面最多留幾個字。
const SNIPPET_MAX: usize = 300;
const SNIPPET_LEAD: usize = 40;

/// 節點文件裡符合的一行。
#[derive(Clone, Debug, PartialEq)]
pub struct DocHit {
    /// 從 1 開始。
    pub line: usize,
    /// 這一行的第一處是整份文件的第幾處（從 0 開始，見 [`doc_matches`]）。
    pub first: usize,
    /// 清單上顯示的文字，太長時只留符合處附近。
    pub text: String,
    pub ranges: Vec<Range<usize>>,
}

/// 清單上的一筆：`doc` 是 None 表示節點名稱符合，否則是該節點的第幾個 [`DocHit`]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub node: NodeId,
    pub doc: Option<usize>,
}

/// 每一行的起點與內容（不含換行）。
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_inclusive('\n').scan(0, |at, line| {
        let start = *at;
        *at += line.len();
        Some((start, line.trim_end_matches(['\n', '\r'])))
    })
}

/// 整份文件裡符合的範圍；一行一行找，不跨行。
pub fn doc_matches(re: &Regex, text: &str) -> Vec<Range<usize>> {
    lines(text)
        .flat_map(|(start, line)| {
            matches(re, line)
                .into_iter()
                .map(move |r| start + r.start..start + r.end)
        })
        .collect()
}

fn doc_hits(re: &Regex, text: &str) -> Vec<DocHit> {
    let mut hits = Vec::new();
    let mut first = 0;
    for (i, (_, line)) in lines(text).enumerate() {
        let found = matches(re, line);
        if found.is_empty() {
            continue;
        }
        let count = found.len();
        let (text, ranges) = snippet(line, &found);
        hits.push(DocHit {
            line: i + 1,
            first,
            text,
            ranges,
        });
        first += count;
    }
    hits
}

/// 去掉縮排；第一個符合的地方太後面時從它前面一點開始，免得在清單上看不到。
fn snippet(line: &str, ranges: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let hit = ranges[0].start;
    let indent = (line.len() - line.trim_start().len()).min(hit);
    let lead = line[indent..hit]
        .char_indices()
        .rev()
        .nth(SNIPPET_LEAD)
        .map(|(i, c)| indent + i + c.len_utf8());
    let (start, prefix) = lead.map_or((indent, ""), |i| (i, "…"));
    let end = line[start..]
        .char_indices()
        .nth(SNIPPET_MAX)
        .map_or(line.len(), |(i, _)| start + i);
    let ranges = ranges
        .iter()
        .map(|r| r.start.max(start)..r.end.min(end))
        .filter(|r| r.start < r.end)
        .map(|r| prefix.len() + r.start - start..prefix.len() + r.end - start)
        .collect();
    (format!("{prefix}{}", &line[start..end]), ranges)
}

/// 搜尋結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hits {
    /// 名稱或文件符合的節點，由上往下（前序）。
    pub nodes: Vec<NodeId>,
    /// 各節點名稱裡符合的範圍。
    pub ranges: HashMap<NodeId, Vec<Range<usize>>>,
    /// 各節點文件裡符合的行。
    pub docs: HashMap<NodeId, Vec<DocHit>>,
    /// 清單的每一筆：依節點順序，名稱在前、文件的各行在後。
    pub rows: Vec<Row>,
    /// 符合但被待辦篩選藏起來的節點數。
    pub hidden: usize,
}

/// `docs` 是要一起找的節點文件；不找文件時是空的。
pub fn search(
    tree: &Tree,
    re: &Regex,
    hidden: &HashSet<NodeId>,
    docs: &HashMap<Uid, String>,
) -> Hits {
    let mut hits = Hits::default();
    for n in tree.descendants(ROOT) {
        let found = matches(re, tree.name(n));
        let in_doc = tree
            .uid(n)
            .and_then(|u| docs.get(&u))
            .map(|text| doc_hits(re, text))
            .unwrap_or_default();
        if found.is_empty() && in_doc.is_empty() {
            continue;
        }
        if hidden.contains(&n) {
            hits.hidden += 1;
            continue;
        }
        hits.nodes.push(n);
        if !found.is_empty() {
            hits.rows.push(Row { node: n, doc: None });
            hits.ranges.insert(n, found);
        }
        if !in_doc.is_empty() {
            hits.rows.extend((0..in_doc.len()).map(|i| Row {
                node: n,
                doc: Some(i),
            }));
            hits.docs.insert(n, in_doc);
        }
    }
    hits
}

impl Hits {
    /// 從 `from` 往後（或往前）的下一個結果，頭尾相接。`from` 不必是結果之一。
    pub fn step(&self, tree: &Tree, from: Option<NodeId>, forward: bool) -> Option<NodeId> {
        let edge = if forward {
            self.nodes.first()
        } else {
            self.nodes.last()
        };
        let Some(from) = from else {
            return edge.copied();
        };
        let order: HashMap<NodeId, usize> = tree
            .descendants(ROOT)
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n, i))
            .collect();
        let at = |n: &NodeId| order.get(n).copied();
        let here = at(&from);
        let next = if forward {
            self.nodes.iter().find(|n| at(n) > here)
        } else {
            self.nodes.iter().rev().find(|n| at(n) < here)
        };
        next.or(edge).copied()
    }
}

/// 把名稱裡的範圍換成換行後每一行裡的範圍。換行時行尾的空白會去掉；
/// 最後一行可能接著子節點數，那部分不屬於名稱。
pub fn line_ranges(
    name: &str,
    lines: &[String],
    ranges: &[Range<usize>],
) -> Vec<Vec<Range<usize>>> {
    let mut pos = 0;
    lines
        .iter()
        .map(|line| {
            let rest = name.get(pos..).unwrap_or("");
            if !line.starts_with(char::is_whitespace) {
                pos += rest.len() - rest.trim_start().len();
            }
            let (start, end) = (pos, pos + line.len());
            pos = end;
            ranges
                .iter()
                .map(|r| r.start.max(start)..r.end.min(end))
                .filter(|r| r.start < r.end)
                .map(|r| r.start - start..r.end - start)
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(pattern: &str, case: bool, regex: bool, text: &str) -> Vec<Range<usize>> {
        let re = compile(
            pattern,
            Options {
                case,
                regex,
                docs: false,
            },
        )
        .unwrap()
        .unwrap();
        matches(&re, text)
    }

    #[test]
    fn plain_text_and_case() {
        assert_eq!(find("on", false, false, "PowerOn on"), [5..7, 8..10]);
        assert_eq!(find("on", true, false, "PowerOn on"), [8..10]);
        // 一般搜尋時，規則運算式的符號只是文字。
        assert_eq!(find("a.b", false, false, "axb a.b"), [4..7]);
        assert_eq!(find("設定", false, false, "開機設定"), [6..12]);
    }

    #[test]
    fn regex_and_errors() {
        assert_eq!(find(r"\d+", false, true, "a12b3"), [1..3, 4..5]);
        assert!(find("x*", false, true, "abc").is_empty());
        let regex = Options {
            regex: true,
            ..Options::default()
        };
        assert_eq!(compile("(a", regex).unwrap_err(), "unclosed group");
        assert!(compile("", regex).unwrap().is_none());
    }

    #[test]
    fn steps_in_tree_order_and_wraps() {
        let mut t = Tree::new();
        let a = t.add_path(&["R", "x1"]).unwrap();
        let b = t.add_path(&["R", "B"]).unwrap();
        let c = t.add_path(&["R", "B", "x2"]).unwrap();
        let d = t.add_path(&["R", "x3"]).unwrap();
        let re = compile("x", Options::default()).unwrap().unwrap();
        let hits = search(&t, &re, &HashSet::new(), &HashMap::new());
        assert_eq!(hits.nodes, [a, c, d]);
        assert_eq!(hits.step(&t, None, true), Some(a));
        assert_eq!(hits.step(&t, None, false), Some(d));
        assert_eq!(hits.step(&t, Some(a), true), Some(c));
        assert_eq!(hits.step(&t, Some(d), true), Some(a));
        assert_eq!(hits.step(&t, Some(a), false), Some(d));
        // 選取的不是結果：從它的位置往前後找。
        assert_eq!(hits.step(&t, Some(b), true), Some(c));
        assert_eq!(hits.step(&t, Some(b), false), Some(a));

        let hits = search(&t, &re, &HashSet::from([c]), &HashMap::new());
        assert_eq!((hits.nodes, hits.hidden), (vec![a, d], 1));
        assert_eq!(Hits::default().step(&t, Some(a), true), None);
    }

    #[test]
    fn documents_are_listed_after_their_node() {
        let mut t = Tree::new();
        let a = t.add_path(&["R", "set"]).unwrap();
        let b = t.add_path(&["R", "B"]).unwrap();
        let docs = HashMap::from([
            (t.uid(a).unwrap(), "none".to_string()),
            (
                t.uid(b).unwrap(),
                "first\n\n  set and Set\r\nlast 設 set".to_string(),
            ),
        ]);
        let re = compile("set", Options::default()).unwrap().unwrap();
        let hits = search(&t, &re, &HashSet::new(), &docs);
        assert_eq!(hits.nodes, [a, b]);
        let row = |node, doc| Row { node, doc };
        assert_eq!(hits.rows, [row(a, None), row(b, Some(0)), row(b, Some(1))]);
        let found = &hits.docs[&b];
        assert_eq!((found[0].line, found[0].first), (3, 0));
        assert_eq!(found[0].text, "set and Set");
        assert_eq!(found[0].ranges, [0..3, 8..11]);
        // 第 3 行有兩處，所以第 4 行從第 2 處開始。
        assert_eq!((found[1].line, found[1].first), (4, 2));

        let text = &docs[&t.uid(b).unwrap()];
        let all: Vec<&str> = doc_matches(&re, text)
            .into_iter()
            .map(|r| &text[r])
            .collect();
        assert_eq!(all, ["set", "Set", "set"]);
        assert_eq!(
            search(&t, &re, &HashSet::from([b]), &docs).hidden,
            1,
            "只有文件符合的節點被藏起來也要算"
        );
    }

    #[test]
    fn replace_literal_and_groups() {
        let of = |text, regex| {
            let o = Options {
                regex,
                ..Options::default()
            };
            compile(text, o).unwrap().unwrap()
        };
        assert_eq!(replace(&of("a.", false), "a.b A.", "$1", false), "$1b $1");
        let re = of(r"(\w+)-(\d+)", true);
        assert_eq!(replace(&re, "x-1, y-2", "$2:${1}", true), "1:x, 2:y");
        // 空字串的比對不取代，和搜尋結果一致。
        assert_eq!(replace(&of("x*", true), "axb", "-", true), "a-b");
        assert_eq!(
            replace_doc(&of("^a|b$", true), "ab\n\nab\r\nxb", "_", true),
            "__\n\n__\r\nx_"
        );
    }

    #[test]
    fn snippet_keeps_the_match_in_sight() {
        let line = format!("{}set{}", "字".repeat(100), "x".repeat(500));
        let (text, ranges) = snippet(&line, &[300..303]);
        assert!(text.starts_with('…') && text.chars().count() == SNIPPET_MAX + 1);
        assert_eq!(&text[ranges[0].clone()], "set");
        assert_eq!(text[..ranges[0].start].chars().count(), SNIPPET_LEAD + 1);
    }

    #[test]
    fn ranges_follow_wrapped_lines() {
        let lines = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // "lo wo" 跨行，行尾的空白已經去掉。
        assert_eq!(
            line_ranges("hello  world", &lines(&["hello", "world (3)"]), &[3..9]),
            [vec![3..5], vec![0..2]]
        );
        assert_eq!(
            line_ranges("設定值", &lines(&["設", "定值"]), &[3..9]),
            [vec![], vec![0..6]]
        );
        assert_eq!(
            line_ranges("ab", &lines(&["ab (2)"]), &[0..2]),
            [vec![0..2]]
        );
    }
}
