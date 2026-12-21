//! 樹狀圖（§5.3）：`├─`、`└─`，每行 CRLF。TaskNode 名稱前加 `[ ] `／`[-] `／`[v] `。

use crate::tree::{NodeId, ROOT, TaskState, Tree};

/// TaskNode 的前綴；一般節點不加。
fn prefix(tree: &Tree, id: NodeId) -> &'static str {
    match tree.task(id) {
        None => "",
        Some(TaskState::ToDo) => "[ ] ",
        Some(TaskState::OnGoing) => "[-] ",
        Some(TaskState::Done) => "[v] ",
    }
}

pub fn write(tree: &Tree) -> String {
    let mut out = String::new();
    for &top in tree.children(ROOT) {
        out.push_str(prefix(tree, top));
        out.push_str(tree.name(top));
        out.push_str("\r\n");
        write_children(tree, top, "", &mut out);
    }
    out
}

fn write_children(tree: &Tree, id: NodeId, indent: &str, out: &mut String) {
    let kids = tree.children(id);
    for (i, &c) in kids.iter().enumerate() {
        let last = i + 1 == kids.len();
        out.push_str(indent);
        out.push_str(if last { "└─ " } else { "├─ " });
        out.push_str(prefix(tree, c));
        out.push_str(tree.name(c));
        out.push_str("\r\n");
        let next = format!("{indent}{}", if last { "   " } else { "│  " });
        write_children(tree, c, &next, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_connectors() {
        let mut t = Tree::new();
        t.add_path(&["Device", "Motor", "Axis X"]);
        t.add_path(&["Device", "Info"]);
        assert_eq!(write(&t), "Device\r\n├─ Motor\r\n│  └─ Axis X\r\n└─ Info\r\n");
        assert_eq!(write(&Tree::new()), "");
    }

    #[test]
    fn task_nodes_get_prefixes() {
        let mut t = Tree::new();
        let a = t.add_path(&["P", "A"]).unwrap();
        let b = t.add_path(&["P", "B"]).unwrap();
        let c = t.add_path(&["P", "C"]).unwrap();
        let p = t.parent(a).unwrap();
        t.set_task(p, Some(TaskState::OnGoing));
        t.set_task(a, Some(TaskState::ToDo));
        t.set_task(b, Some(TaskState::Done));
        let _ = c;
        assert_eq!(write(&t), "[-] P\r\n├─ [ ] A\r\n├─ [v] B\r\n└─ C\r\n");
        // CSV 維持單純：不加前綴。
        assert!(!crate::formats::csv::write(&t).unwrap().contains('['));
    }
}
