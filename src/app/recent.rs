//! 最近開啟的檔案：記在執行檔旁邊的 `recent.txt`，一行一個路徑，最新的在最前面，最多 10 筆。

use std::path::{Path, PathBuf};

pub const MAX: usize = 10;

fn store_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join("recent.txt"))
}

/// Windows 路徑不分大小寫，比對時一律轉小寫。
fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

fn parse(text: &str) -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let p = PathBuf::from(line);
        if !list.iter().any(|q| same(q, &p)) {
            list.push(p);
        }
        if list.len() == MAX {
            break;
        }
    }
    list
}

fn format(list: &[PathBuf]) -> String {
    list.iter()
        .map(|p| format!("{}\r\n", p.display()))
        .collect()
}

/// 把 `path` 放到最前面；重複的拿掉，超過上限的最舊項目被擠掉。
fn pushed(mut list: Vec<PathBuf>, path: &Path) -> Vec<PathBuf> {
    list.retain(|p| !same(p, path));
    list.insert(0, path.to_path_buf());
    list.truncate(MAX);
    list
}

pub fn load() -> Vec<PathBuf> {
    store_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse(&t))
        .unwrap_or_default()
}

/// 寫入失敗（例如執行檔放在唯讀資料夾）時不打擾使用者，只是不記錄。
fn save(list: &[PathBuf]) {
    if let Some(p) = store_path() {
        let _ = std::fs::write(p, format(list));
    }
}

pub fn add(path: &Path) {
    save(&pushed(load(), path));
}

pub fn remove(path: &Path) {
    let mut list = load();
    list.retain(|p| !same(p, path));
    save(&list);
}

pub fn clear() {
    save(&[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_dedups_and_caps() {
        let mut list = Vec::new();
        for i in 0..12 {
            list = pushed(list, Path::new(&format!("C:\\f{i}.mindmap")));
        }
        assert_eq!(list.len(), MAX);
        assert_eq!(list[0], Path::new("C:\\f11.mindmap"));
        assert_eq!(list[9], Path::new("C:\\f2.mindmap"));
        let list = pushed(list, Path::new("c:\\F5.MINDMAP"));
        assert_eq!(list.len(), MAX);
        assert_eq!(list[0], Path::new("c:\\F5.MINDMAP"));
        assert!(
            !list[1..]
                .iter()
                .any(|p| same(p, Path::new("C:\\f5.mindmap")))
        );
    }

    #[test]
    fn parse_round_trip() {
        let list = vec![
            PathBuf::from("C:\\a b\\x.mindmap"),
            PathBuf::from("D:\\y.csv"),
        ];
        assert_eq!(parse(&format(&list)), list);
        assert_eq!(parse("\n  \nC:\\a\nc:\\A\n"), [PathBuf::from("C:\\a")]);
    }
}
