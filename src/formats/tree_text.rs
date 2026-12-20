//! 樹狀文字（§5.3）：`├─`、`└─`，每行 CRLF。

use crate::tree::{NodeId, ROOT, Tree};

pub fn write(tree: &Tree) -> String {
    let mut out = String::new();
    for &top in tree.children(ROOT) {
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
}
