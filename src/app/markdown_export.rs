//! 匯出 Markdown（§10.7）的檔案端：讀節點文件，並把文件裡的本機路徑換成匯出後仍然有效的路徑。

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::text::{TextView, TextViewState};
use gpui_kit::{Context, Entity};

use super::doc_window::markdown_view;
use super::html_export::percent_decode;
use crate::docs;
use crate::formats::markdown;
use crate::tree::{ROOT, Tree, Uid};

/// 匯出當下的快照。
pub struct MarkdownJob {
    title: String,
    tree: Tree,
    docs: HashMap<Uid, String>,
    docs_dir: PathBuf,
}

impl MarkdownJob {
    /// 讀出 `with_docs` 的文件；同時回傳讀不到的節點路徑。
    pub fn read(
        title: String,
        tree: Tree,
        docs_dir: Option<PathBuf>,
        with_docs: &HashSet<Uid>,
    ) -> (Self, Vec<String>) {
        let mut texts = HashMap::new();
        let mut failed = Vec::new();
        if let Some(dir) = &docs_dir {
            for n in tree.descendants(ROOT) {
                let Some(uid) = tree.uid(n).filter(|u| with_docs.contains(u)) else {
                    continue;
                };
                match docs::read_doc(dir, uid) {
                    Ok(doc) => {
                        texts.insert(uid, doc.text);
                    }
                    Err(_) => failed.push(tree.path_names(n).join(" > ")),
                }
            }
        }
        let job = MarkdownJob {
            title,
            tree,
            docs: texts,
            docs_dir: docs_dir.unwrap_or_default(),
        };
        (job, failed)
    }

    /// `target` 是要存的檔案，本機路徑改成相對於它；None（複製、預覽）時改成絕對路徑。
    pub fn text(&self, target: Option<&Path>) -> String {
        let base = target.and_then(Path::parent);
        markdown::write(&self.title, &self.tree, &self.docs, &|p| {
            relink(p, &self.docs_dir, base)
        })
    }
}

/// 匯出文字的預覽：大綱的連結跳到下方的文件，本機圖片從 `file:` 路徑讀。
pub fn preview(view: &Entity<TextViewState>) -> TextView {
    let target = view.downgrade();
    markdown_view(view)
        .image_source(|url| match local_file(url) {
            Some(file) => Arc::<Path>::from(file).into(),
            None => url.clone().into(),
        })
        .on_link_click(move |url, event, _, cx| {
            if !event.standard_click() {
                return;
            }
            match url.strip_prefix('#') {
                Some(anchor) => {
                    let _ = target.update(cx, |view, cx| jump(view, anchor, cx));
                }
                None => cx.open_url(url),
            }
        })
}

/// 捲到 `<a id="{anchor}"></a>` 後面的標題。
fn jump(view: &mut TextViewState, anchor: &str, cx: &mut Context<TextViewState>) {
    let text = view.rendered_text();
    let Some(range) = heading_after(text.source(), anchor) else {
        return;
    };
    if let Some(range) = text.range_for_source(range) {
        // 先到最底再往回捲，標題才會停在畫面上緣，看得到下面的內容。
        view.list_state().scroll_to_end();
        let _ = view.reveal_range(range, cx);
    }
}

fn heading_after(source: &str, anchor: &str) -> Option<std::ops::Range<usize>> {
    let mark = format!("<a id=\"{anchor}\"></a>\n\n## ");
    let start = source.find(&mark)? + mark.len();
    let len = source[start..].find('\n').unwrap_or(source.len() - start);
    Some(start..start + len)
}

/// `file:` 網址 → 檔案路徑；其他網址回 None。
fn local_file(url: &str) -> Option<PathBuf> {
    let path = url.strip_prefix("file:")?;
    let path = path.split(['#', '?']).next().unwrap_or(path);
    // `file:///D:/x` 去掉三條斜線；`file://server/share` 保留兩條。
    let path = match path.strip_prefix("///") {
        Some(p) if cfg!(windows) => p,
        Some(_) => &path[2..],
        None => path,
    };
    Some(PathBuf::from(percent_decode(path)))
}

/// 相對於 `dir` 的路徑 → 相對於 `base`；沒有 `base` 或不在同一個磁碟時是 `file:///` 絕對路徑。
fn relink(link: &str, dir: &Path, base: Option<&Path>) -> String {
    // 保留 `?` 或 `#` 之後的部分。
    let cut = link.find(['#', '?']).unwrap_or(link.len());
    let (path, suffix) = link.split_at(cut);
    let file = clean(&dir.join(percent_decode(path)));
    let shown = match base.and_then(|b| relative(&file, &clean(b))) {
        Some(r) => encode(&r),
        None => {
            let abs = encode(&file.to_string_lossy().replace('\\', "/"));
            if abs.starts_with('/') {
                // `//server/share` 只差前面的協定；`/home` 要補成三條斜線。
                let head = if abs.starts_with("//") {
                    "file:"
                } else {
                    "file://"
                };
                format!("{head}{abs}")
            } else {
                format!("file:///{abs}")
            }
        }
    };
    format!("{shown}{suffix}")
}

/// 去掉 `.` 與 `..`（不碰檔案系統）。
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn relative(file: &Path, base: &Path) -> Option<String> {
    let text = |c: &Component| c.as_os_str().to_string_lossy().into_owned();
    let same = |a: &Component, b: &Component| {
        let (a, b) = (text(a), text(b));
        // Windows 路徑不分大小寫。
        a == b || cfg!(windows) && a.to_lowercase() == b.to_lowercase()
    };
    let (f, b): (Vec<_>, Vec<_>) = (file.components().collect(), base.components().collect());
    let common = f.iter().zip(&b).take_while(|(x, y)| same(x, y)).count();
    if common == 0 {
        return None;
    }
    let mut parts = vec!["..".to_string(); b.len() - common];
    parts.extend(f[common..].iter().map(text));
    Some(parts.join("/"))
}

/// 會破壞 Markdown 連結的字元改成 `%XX`；中文保持原樣。
fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if matches!(c, ' ' | '(' | ')' | '<' | '>' | '%' | '#' | '?') {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(all(test, windows))]
mod tests {
    use super::{MarkdownJob, heading_after, local_file, relink};
    use crate::docs;
    use crate::tree::Tree;
    use std::collections::HashSet;
    use std::path::Path;

    #[test]
    fn paths_follow_the_target() {
        let dir = Path::new(r"D:\maps\a_docs");
        let to = |link: &str, base: &str| relink(link, dir, Some(Path::new(base)));
        assert_eq!(to("img/x.png", r"D:\maps"), "a_docs/img/x.png");
        assert_eq!(
            to("img/x.png", r"d:\Maps\out\deep"),
            "../../a_docs/img/x.png"
        );
        assert_eq!(
            to("../b%20c (1).png#f", r"D:\maps"),
            "b%20c%20%281%29.png#f"
        );
        assert_eq!(to("圖.png", r"E:\"), "file:///D:/maps/a_docs/圖.png");
        assert_eq!(relink("./x.png", dir, None), "file:///D:/maps/a_docs/x.png");
        assert_eq!(
            relink("x.png", Path::new(r"\\srv\share\a_docs"), None),
            "file://srv/share/a_docs/x.png"
        );
    }

    #[test]
    fn preview_reads_back_file_urls() {
        for (link, dir, file) in [
            ("a b%20(1).png", r"D:\maps", "D:/maps/a b (1).png"),
            ("x.png?v=1", r"\\srv\share", "//srv/share/x.png"),
        ] {
            let url = relink(link, Path::new(dir), None);
            assert_eq!(local_file(&url).unwrap(), Path::new(file), "{url}");
        }
        assert!(local_file("https://e.com/a.png").is_none());
    }

    #[test]
    fn outline_links_find_their_heading() {
        let mut t = Tree::new();
        let a = t.add_path(&["R", "A"]).unwrap();
        let docs = std::collections::HashMap::from([(t.uid(a).unwrap(), "hi".to_string())]);
        let text = crate::formats::markdown::write("T", &t, &docs, &|p| p.to_string());
        let text = text.replace("\r\n", "\n");
        assert_eq!(&text[heading_after(&text, "doc-1").unwrap()], "R > A");
        assert!(heading_after(&text, "doc-2").is_none());
    }

    #[test]
    fn unreadable_docs_are_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut t = Tree::new();
        let a = t.add_path(&["R", "A"]).unwrap();
        let b = t.add_path(&["R", "B"]).unwrap();
        let (ua, ub) = (t.uid(a).unwrap(), t.uid(b).unwrap());
        docs::write_doc(tmp.path(), ua, "\u{feff}hi\r\n![](p.png)".as_bytes()).unwrap();
        let (job, failed) = MarkdownJob::read(
            "T".into(),
            t,
            Some(tmp.path().to_path_buf()),
            &HashSet::from([ua, ub]),
        );
        assert_eq!(failed, ["R > B"]);
        let text = job.text(Some(&tmp.path().join("out.md")));
        assert!(
            text.contains("## R > A\r\n\r\nhi\r\n![](p.png)\r\n"),
            "{text}"
        );
        assert!(!text.contains("## R > B"));
    }
}
