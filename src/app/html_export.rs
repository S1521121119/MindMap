//! 匯出網頁（§10.7）的檔案端：讀節點文件、把文件裡的本機圖片轉成 data URI，再交給 `formats::html`。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::docs;
use crate::formats::html::{self, Page, markdown};
use crate::tree::{NodeId, ROOT, Tree};

/// 背景執行緒需要的一切：匯出當下的快照。
pub struct HtmlJob {
    pub title: String,
    pub tree: Tree,
    pub expanded: HashSet<NodeId>,
    pub selected: Option<NodeId>,
    /// 文件資料夾；文件還沒存檔過就是 None。
    pub docs_dir: Option<PathBuf>,
    /// 有文件的 uid（`MindMap.docs`）。
    pub with_docs: HashSet<crate::tree::Uid>,
}

/// 讀不到的文件與圖片一律略過，匯出照常完成。
pub fn build(job: &HtmlJob) -> String {
    let mut docs_html = HashMap::new();
    if let Some(dir) = &job.docs_dir {
        for id in job.tree.descendants(ROOT) {
            let Some(uid) = job.tree.uid(id).filter(|u| job.with_docs.contains(u)) else {
                continue;
            };
            let Ok(bytes) = fs::read(docs::doc_path(dir, uid)) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let md = text.strip_prefix('\u{feff}').unwrap_or(&text);
            docs_html.insert(
                uid,
                markdown::to_html(md, &mut |path| load_image(dir, path)),
            );
        }
    }
    let is_expanded = |n: NodeId| job.expanded.contains(&n);
    html::write(&Page {
        title: &job.title,
        tree: &job.tree,
        is_expanded: &is_expanded,
        selected: job.selected,
        docs: &docs_html,
    })
}

/// 相對於文件資料夾的圖片路徑 → data URI；不是檔案或副檔名不認得就回 None。
fn load_image(dir: &Path, path: &str) -> Option<String> {
    let path = path.split(['#', '?']).next().unwrap_or(path);
    let file = dir.join(percent_decode(path));
    let mime = match file.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    };
    if !file.is_file() {
        return None;
    }
    let bytes = fs::read(file).ok()?;
    Some(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// `%E4%B8%AD` → 中；不合法的 `%` 原樣保留，解出來不是 UTF-8 就用替代字元。
pub(super) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(&h), Some(&l)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex(h), hex(l))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_handles_utf8_and_bad_escapes() {
        assert_eq!(percent_decode("img/%E5%9C%96%20a.png"), "img/圖 a.png");
        assert_eq!(percent_decode("100%.png"), "100%.png");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
    }

    #[test]
    fn images_resolve_against_docs_dir() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("img")).unwrap();
        fs::write(tmp.path().join("img/中 文.PNG"), [1, 2, 3]).unwrap();
        fs::write(tmp.path().join("note.txt"), "x").unwrap();
        assert_eq!(
            load_image(tmp.path(), "img/%E4%B8%AD%20%E6%96%87.PNG").as_deref(),
            Some("data:image/png;base64,AQID")
        );
        assert!(load_image(tmp.path(), "img/中 文.PNG?v=1").is_some());
        assert!(load_image(tmp.path(), "note.txt").is_none());
        assert!(load_image(tmp.path(), "img").is_none());
        assert!(load_image(tmp.path(), "missing.png").is_none());
    }

    #[test]
    fn build_reads_docs_and_skips_unreadable_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let mut tree = Tree::new();
        let (a, b) = (
            tree.add_path(&["甲"]).unwrap(),
            tree.add_path(&["乙"]).unwrap(),
        );
        let (ua, ub) = (tree.uid(a).unwrap(), tree.uid(b).unwrap());
        fs::write(
            docs::doc_path(tmp.path(), ua),
            "\u{feff}# 甲的文件\r\n\r\n![x](p.gif)\r\n",
        )
        .unwrap();
        fs::write(tmp.path().join("p.gif"), [9]).unwrap();
        let job = HtmlJob {
            title: "t".into(),
            tree,
            expanded: HashSet::new(),
            selected: None,
            docs_dir: Some(tmp.path().to_path_buf()),
            with_docs: HashSet::from([ua, ub]),
        };
        let out = build(&job);
        assert!(out.contains("<h1>甲的文件</h1>"), "{out}");
        assert!(out.contains("src=\"data:image/gif;base64,CQ==\""), "{out}");
        assert_eq!(out.matches("<template").count(), 1);
    }
}
