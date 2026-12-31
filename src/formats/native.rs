//! 原生格式 `.mindmap`（§5.5）：UTF-8 JSON，縮排兩個空白，CRLF。

use std::collections::HashSet;

use serde_json::Value;

use crate::formats::Warnings;
use crate::tree::{ROOT, Subtree, TaskState, Tree, Uid, normalize_name};

pub const VERSION: u64 = 1;

/// 寫出整棵樹；`expanded` 是展開中的節點。
pub fn write(tree: &Tree, expanded: &HashSet<Uid>) -> String {
    write_roots(&tree.snapshots(tree.children(ROOT)), None, expanded)
}

/// 寫出一串第一層快照給剪貼簿用；不寫展開狀態。
pub fn write_subtrees(roots: &[Subtree], docs_dir: Option<&str>) -> String {
    write_roots(roots, docs_dir, &HashSet::new())
}

fn write_roots(roots: &[Subtree], docs_dir: Option<&str>, expanded: &HashSet<Uid>) -> String {
    let mut out = String::from("{\r\n  \"format\": \"mindmap\",\r\n  \"version\": 1,\r\n");
    if let Some(dir) = docs_dir {
        out.push_str(&format!("  \"docs_dir\": {},\r\n", json_str(dir)));
    }
    if roots.is_empty() {
        out.push_str("  \"nodes\": []\r\n}\r\n");
        return out;
    }
    out.push_str("  \"nodes\": [\r\n");
    write_list(roots, 2, expanded, &mut out);
    out.push_str("  ]\r\n}\r\n");
    out
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn write_list(nodes: &[Subtree], level: usize, expanded: &HashSet<Uid>, out: &mut String) {
    let pad = "  ".repeat(level);
    for (i, n) in nodes.iter().enumerate() {
        out.push_str(&format!(
            "{pad}{{\r\n{pad}  \"name\": {}",
            json_str(&n.name)
        ));
        if let Some(uid) = n.uid {
            out.push_str(&format!(",\r\n{pad}  \"uid\": \"{uid}\""));
        }
        if let Some(task) = n.task {
            out.push_str(&format!(",\r\n{pad}  \"type\": \"{}\"", task.key()));
        }
        if !n.children.is_empty() {
            if n.uid.is_some_and(|u| expanded.contains(&u)) {
                out.push_str(&format!(",\r\n{pad}  \"expanded\": true"));
            }
            out.push_str(&format!(",\r\n{pad}  \"children\": [\r\n"));
            write_list(&n.children, level + 2, expanded, out);
            out.push_str(&format!("{pad}  ]"));
        }
        out.push_str(&format!("\r\n{pad}}}"));
        out.push_str(if i + 1 < nodes.len() { ",\r\n" } else { "\r\n" });
    }
}

/// 讀取結果：第一層快照、剪貼簿的 `docs_dir`、展開中的節點、警告。
pub struct Parsed {
    pub roots: Vec<Subtree>,
    pub docs_dir: Option<String>,
    pub expanded: HashSet<Uid>,
    pub warnings: Warnings,
}

fn invalid(reason: &str) -> String {
    format!("不是有效的 MindMap 檔：{reason}")
}

/// 解析文字。`rename_top` 為 false 時第一層同名保持同名（剪貼簿，§5.4）。
pub fn parse(text: &str, rename_top: bool) -> Result<Parsed, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(text).map_err(|e| invalid(&e.to_string()))?;
    let Value::Object(obj) = value else {
        return Err(invalid("最外層不是物件"));
    };
    if obj.get("format").and_then(Value::as_str) != Some("mindmap") {
        return Err(invalid("format 不是 \"mindmap\""));
    }
    let version = match obj.get("version").and_then(Value::as_u64) {
        Some(v) if v >= 1 => v,
        _ => return Err(invalid("version 缺少或不是正整數")),
    };
    let Some(Value::Array(nodes)) = obj.get("nodes") else {
        return Err(invalid("nodes 缺少或不是陣列"));
    };
    if version > VERSION {
        return Err(format!(
            "這個檔案是較新版本的 MindMap 建立的（version {version}），無法開啟。"
        ));
    }
    let mut ctx = Ctx {
        warnings: Warnings::default(),
        seen: HashSet::new(),
        expanded: HashSet::new(),
    };
    let roots = ctx.list(nodes, &[], rename_top);
    Ok(Parsed {
        roots,
        docs_dir: obj
            .get("docs_dir")
            .and_then(Value::as_str)
            .map(str::to_string),
        expanded: ctx.expanded,
        warnings: ctx.warnings,
    })
}

/// 讀檔：同層一律避開同名，回傳整棵樹、展開中的節點與警告。
pub fn read(text: &str) -> Result<(Tree, HashSet<Uid>, Warnings), String> {
    let parsed = parse(text, true)?;
    Ok((
        Tree::from_subtrees(&parsed.roots),
        parsed.expanded,
        parsed.warnings,
    ))
}

struct Ctx {
    warnings: Warnings,
    seen: HashSet<Uid>,
    expanded: HashSet<Uid>,
}

fn show(path: &[String]) -> String {
    path.join(" > ")
}

fn nth(path: &[String], i: usize) -> String {
    let base = show(path);
    if base.is_empty() {
        format!("(第 {i} 個子節點)")
    } else {
        format!("{base} (第 {i} 個子節點)")
    }
}

impl Ctx {
    fn list(&mut self, items: &[Value], path: &[String], rename: bool) -> Vec<Subtree> {
        let mut out: Vec<Subtree> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let Value::Object(obj) = item else {
                self.warnings
                    .push(format!("節點資料格式不對，已略過：{}", nth(path, i + 1)));
                continue;
            };
            let name = obj.get("name").and_then(Value::as_str).map(normalize_name);
            let Some(mut name) = name.filter(|n| !n.is_empty() && !n.contains('|')) else {
                self.warnings
                    .push(format!("節點名稱無效，已略過：{}", nth(path, i + 1)));
                continue;
            };
            if rename && out.iter().any(|s| s.name == name) {
                let base = name.clone();
                let mut k = 2;
                while out.iter().any(|s| s.name == name) {
                    name = format!("{base} - {k}");
                    k += 1;
                }
                let mut p = path.to_vec();
                p.push(name.clone());
                self.warnings
                    .push(format!("同層有重複的名稱，已改名：{}", show(&p)));
            }
            let mut my_path = path.to_vec();
            my_path.push(name.clone());
            let uid = match obj.get("uid").and_then(Value::as_str).and_then(Uid::parse) {
                None => {
                    self.warnings
                        .push(format!("節點的 uid 無效，已重新產生：{}", show(&my_path)));
                    Uid::random()
                }
                Some(u) if !self.seen.insert(u) => {
                    self.warnings
                        .push(format!("節點的 uid 重複，已重新產生：{}", show(&my_path)));
                    Uid::random()
                }
                Some(u) => u,
            };
            self.seen.insert(uid);
            // 只是畫面狀態：值不對就當作收合，不警告。
            if obj.get("expanded").and_then(Value::as_bool) == Some(true) {
                self.expanded.insert(uid);
            }
            // 不認得的 type 當成一般節點，存檔時就不再寫出。
            let task = match obj.get("type") {
                None => None,
                Some(v) => {
                    let task = v.as_str().and_then(TaskState::from_key);
                    if task.is_none() {
                        self.warnings.push(format!(
                            "節點的 type 無法辨識，已當成一般節點：{}",
                            show(&my_path)
                        ));
                    }
                    task
                }
            };
            let children = match obj.get("children") {
                None => Vec::new(),
                Some(Value::Array(kids)) => self.list(kids, &my_path, true),
                Some(_) => {
                    self.warnings
                        .push(format!("子節點清單格式不對，已略過：{}", show(&my_path)));
                    Vec::new()
                }
            };
            out.push(Subtree {
                name,
                uid: Some(uid),
                task,
                children,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::NodeId;

    fn write(tree: &Tree) -> String {
        super::write(tree, &HashSet::new())
    }

    fn read(text: &str) -> Result<(Tree, Warnings), String> {
        super::read(text).map(|(t, _, w)| (t, w))
    }

    fn uids(tree: &Tree) -> Vec<(NodeId, Uid)> {
        tree.descendants(ROOT)
            .into_iter()
            .filter_map(|n| tree.uid(n).map(|u| (n, u)))
            .collect()
    }

    fn sample() -> Tree {
        let mut t = Tree::new();
        t.add_path(&["Device", "Motor", "Axis \"X\""]);
        t.add_path(&["Device", "Info"]);
        t.add_path(&["中文"]);
        t
    }

    #[test]
    fn roundtrip_keeps_structure_and_uids() {
        let t = sample();
        let text = write(&t);
        assert!(!text.starts_with('\u{feff}'));
        assert!(text.split("\r\n").all(|l| !l.contains('\n')));
        let (back, w) = read(&text).unwrap();
        assert!(w.is_empty());
        let a: Vec<(String, String)> = uids(&t)
            .iter()
            .map(|&(n, u)| (t.path_names(n).join("/"), u.to_string()))
            .collect();
        let b: Vec<(String, String)> = uids(&back)
            .iter()
            .map(|&(n, u)| (back.path_names(n).join("/"), u.to_string()))
            .collect();
        assert_eq!(a, b);
        assert_eq!(write(&back), text);
    }

    #[test]
    fn rejects_bad_structure() {
        assert!(read("[]").is_err());
        assert!(read(r#"{"format":"mindmap","nodes":[]}"#).is_err());
        assert!(read(r#"{"format":"mindmap","version":"1","nodes":[]}"#).is_err());
        assert!(read(r#"{"format":"mindmap","version":1,"nodes":{}}"#).is_err());
        let newer = read(r#"{"format":"mindmap","version":2,"nodes":[]}"#)
            .err()
            .unwrap();
        assert!(newer.contains("version 2"));
    }

    #[test]
    fn repairs_nodes_with_warnings() {
        let u = "0123456789abcdef0123456789abcdef";
        let text = format!(
            r#"{{"format":"mindmap","version":1,"extra":5,"nodes":[3,{{"name":"  A\nB ","uid":"{u}","children":"x"}},{{"name":"C","uid":"{u}"}},{{"name":"C","uid":"bad"}}]}}"#
        );
        let (tree, w) = read(&text).unwrap();
        let names: Vec<&str> = tree.children(ROOT).iter().map(|&c| tree.name(c)).collect();
        assert_eq!(names, ["A B", "C", "C - 2"]);
        let all = w.joined();
        assert!(all.contains("節點資料格式不對"));
        assert!(all.contains("子節點清單格式不對，已略過：A B"));
        assert!(all.contains("uid 重複，已重新產生：C"));
        assert!(all.contains("同層有重複的名稱，已改名：C - 2"));
        assert!(all.contains("uid 無效"));
        assert!(!all.contains("A B > "));
        assert_eq!(tree.uid(tree.children(ROOT)[0]).unwrap().to_string(), u);
    }

    #[test]
    fn task_type_roundtrip_and_unknown_values() {
        let mut t = sample();
        let axis = t.add_path(&["Device", "Motor", "Axis \"X\""]).unwrap();
        let info = t.add_path(&["Device", "Info"]).unwrap();
        t.set_task(axis, Some(TaskState::OnGoing));
        t.set_task(info, Some(TaskState::Done));
        let text = write(&t);
        assert!(text.contains("\"type\": \"on-going\""));
        assert!(text.contains("\"type\": \"done\""));
        assert_eq!(text.matches("\"type\"").count(), 2);
        let (back, w) = read(&text).unwrap();
        assert!(w.is_empty());
        assert_eq!(write(&back), text);

        let u = "0123456789abcdef0123456789abcdef";
        let text = format!(
            r#"{{"format":"mindmap","version":1,"nodes":[{{"name":"A","uid":"{u}","type":"blocked"}},{{"name":"B","type":"to-do"}}]}}"#
        );
        let (tree, w) = read(&text).unwrap();
        let a = tree.children(ROOT)[0];
        assert_eq!(tree.task(a), None);
        assert_eq!(tree.task(tree.children(ROOT)[1]), Some(TaskState::ToDo));
        assert!(w.joined().contains("type 無法辨識，已當成一般節點：A"));
        assert!(!write(&tree).contains("blocked"));
    }

    #[test]
    fn expanded_roundtrip_and_bad_values() {
        let mut t = sample();
        let device = t.add_path(&["Device"]).unwrap();
        let motor = t.add_path(&["Device", "Motor"]).unwrap();
        let info = t.add_path(&["Device", "Info"]).unwrap();
        let set = |ns: &[NodeId]| -> HashSet<Uid> { ns.iter().filter_map(|&n| t.uid(n)).collect() };
        // 沒有子節點的 Info 不寫。
        let text = super::write(&t, &set(&[device, info]));
        assert_eq!(text.matches("\"expanded\": true").count(), 1);
        let (back, open, w) = super::read(&text).unwrap();
        assert!(w.is_empty());
        assert_eq!(open, set(&[device]));
        assert!(!open.contains(&t.uid(motor).unwrap()));
        assert_eq!(super::write(&back, &open), text);

        // 舊檔沒有這個欄位；值不是 true 就當作收合，沒有警告。
        assert!(super::read(&write(&t)).unwrap().1.is_empty());
        for bad in ["false", "1", "\"true\"", "null"] {
            let (_, open, w) = super::read(&text.replace("true", bad)).unwrap();
            assert!(open.is_empty() && w.is_empty());
        }
        // 剪貼簿不帶展開狀態。
        assert!(!write_subtrees(&t.snapshots(&[device]), None).contains("expanded"));
    }

    #[test]
    fn bom_and_empty_nodes() {
        let (t, _) = read("\u{feff}{\"format\":\"mindmap\",\"version\":1,\"nodes\":[]}").unwrap();
        assert!(t.is_empty());
        assert!(write(&t).contains("\"nodes\": []"));
    }

    #[test]
    fn clipboard_keeps_top_level_duplicates() {
        let s = Subtree {
            name: "X".into(),
            uid: Some(Uid::random()),
            task: None,
            children: vec![],
        };
        let s2 = Subtree {
            uid: Some(Uid::random()),
            ..s.clone()
        };
        let text = write_subtrees(&[s, s2], Some("D:\\a_docs"));
        let p = parse(&text, false).unwrap();
        assert_eq!(p.roots.len(), 2);
        assert_eq!(p.roots[1].name, "X");
        assert_eq!(p.docs_dir.as_deref(), Some("D:\\a_docs"));
    }
}
