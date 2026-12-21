//! 節點文件與存檔的檔案動作（§10.5、§10.9）。只有使用者用「刪除文件」明確要求時才刪文件檔，而且是移到資源回收筒。

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::tree::Uid;

/// `{資料夾}/{主檔名}_docs`。
pub fn docs_dir(file: &Path) -> PathBuf {
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    file.with_file_name(format!("{stem}_docs"))
}

pub fn doc_path(dir: &Path, uid: Uid) -> PathBuf {
    dir.join(format!("{uid}.md"))
}

fn uid_of_file(name: &str) -> Option<Uid> {
    name.strip_suffix(".md").and_then(Uid::parse)
}

/// 列出文件資料夾裡檔名是 `{32 個小寫十六進位字元}.md` 的檔案（不走訪樹）。
pub fn scan(dir: Option<&Path>) -> HashSet<Uid> {
    let Some(entries) = dir.and_then(|d| fs::read_dir(d).ok()) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| uid_of_file(&e.file_name().to_string_lossy()))
        .collect()
}

/// 文件不存在就建立 `# {名稱}` + CRLF（UTF-8，無 BOM）。回傳文件路徑。
pub fn ensure_doc(dir: &Path, uid: Uid, name: &str) -> Result<PathBuf, String> {
    let path = doc_path(dir, uid);
    if path.exists() {
        return Ok(path);
    }
    let result = fs::create_dir_all(dir).and_then(|_| fs::write(&path, format!("# {name}\r\n")));
    result
        .map(|_| path.clone())
        .map_err(|e| format!("無法建立文件：{}\n{e}", path.display()))
}

/// 刪除節點文件：Windows 上移到資源回收筒（可以還原），其他平台直接刪除。文件本來就不在時視為成功。
pub fn delete_doc(dir: &Path, uid: Uid) -> Result<(), String> {
    let path = doc_path(dir, uid);
    if !path.exists() {
        return Ok(());
    }
    recycle(&path).map_err(|e| format!("無法刪除文件：{}\n{e}", path.display()))
}

#[cfg(windows)]
fn recycle(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    use windows::core::PCWSTR;

    // pFrom 是以兩個 NUL 結尾的路徑清單。
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        return Err(format!("錯誤碼 {code:#x}"));
    }
    if op.fAnyOperationsAborted.as_bool() || path.exists() {
        return Err("檔案沒有刪除。".to_string());
    }
    Ok(())
}

#[cfg(not(windows))]
fn recycle(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|e| e.to_string())
}

/// 貼上或拖曳複製後的文件複製結果。
#[derive(Default, Debug)]
pub struct CopyReport {
    pub copied: Vec<Uid>,
    pub unsaved: usize,
    pub failed: Vec<PathBuf>,
}

impl CopyReport {
    /// 有文件沒複製到時的警告文字（標題 `貼上`）。
    pub fn warning(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.unsaved > 0 {
            parts.push(format!(
                "目前的文件還沒存檔，有 {} 份文件沒有複製。",
                self.unsaved
            ));
        }
        if !self.failed.is_empty() {
            let list: Vec<String> = self
                .failed
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            parts.push(format!(
                "有 {} 份文件無法複製：\n{}",
                self.failed.len(),
                list.join("\n")
            ));
        }
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

/// 依「來源 uid → 複本 uid」對照複製文件。`dst` 是目前文件的文件資料夾（沒存檔時為 None）。
pub fn copy_for_paste(src: Option<&Path>, dst: Option<&Path>, map: &[(Uid, Uid)]) -> CopyReport {
    let mut report = CopyReport::default();
    let Some(src) = src else { return report };
    for &(from, to) in map {
        let source = doc_path(src, from);
        if !source.is_file() {
            continue;
        }
        let Some(dst) = dst else {
            report.unsaved += 1;
            continue;
        };
        let ok = fs::create_dir_all(dst).and_then(|_| fs::copy(&source, doc_path(dst, to)));
        match ok {
            Ok(_) => report.copied.push(to),
            Err(_) => report.failed.push(source),
        }
    }
    report
}

/// 另存到新位置：舊資料夾裡所有 `{uid}.md` 複製過去，同名覆蓋；中途失敗就停止。
pub fn copy_all(old: &Path, new: &Path) -> Result<(), String> {
    if old == new {
        return Ok(());
    }
    let Ok(entries) = fs::read_dir(old) else {
        return Ok(());
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if uid_of_file(&name).is_none() || !e.path().is_file() {
            continue;
        }
        fs::create_dir_all(new)
            .and_then(|_| fs::copy(e.path(), new.join(&name)))
            .map_err(|err| format!("無法複製文件：{}\n{err}", e.path().display()))?;
    }
    Ok(())
}

/// 不毀掉原檔的寫檔：先寫同資料夾的暫存檔並 flush，再取代目標。失敗時刪掉暫存檔。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docs_dir_uses_stem() {
        assert_eq!(
            docs_dir(Path::new("D:/work/plan.mindmap")),
            Path::new("D:/work/plan_docs")
        );
    }

    #[test]
    fn create_scan_and_never_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plan_docs");
        let u = Uid::random();
        let p = ensure_doc(&dir, u, "Item 01").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"# Item 01\r\n");
        fs::write(&p, "edited").unwrap();
        ensure_doc(&dir, u, "Other").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "edited");
        fs::write(dir.join("notes.md"), "x").unwrap();
        fs::write(
            dir.join(format!("{}.md", u.to_string().to_uppercase())),
            "x",
        )
        .ok();
        assert_eq!(scan(Some(&dir)), HashSet::from([u]));
        assert!(scan(None).is_empty());
    }

    #[test]
    fn paste_copy_counts_unsaved_and_copies_independently() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a_docs");
        let (u1, u2, c1, c2) = (Uid::random(), Uid::random(), Uid::random(), Uid::random());
        ensure_doc(&src, u1, "A").unwrap();
        let map = [(u1, c1), (u2, c2)];
        let r = copy_for_paste(Some(&src), None, &map);
        assert_eq!(r.unsaved, 1);
        assert!(r.warning().unwrap().contains("有 1 份文件沒有複製"));
        let dst = tmp.path().join("b_docs");
        let r = copy_for_paste(Some(&src), Some(&dst), &map);
        assert_eq!(r.copied, [c1]);
        assert!(r.warning().is_none());
        fs::write(doc_path(&dst, c1), "changed").unwrap();
        assert_eq!(fs::read_to_string(doc_path(&src, u1)).unwrap(), "# A\r\n");
    }

    #[test]
    fn copy_all_moves_every_uid_file() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("A_docs");
        let b = tmp.path().join("B_docs");
        let u = Uid::random();
        ensure_doc(&a, u, "x").unwrap();
        fs::write(a.join("readme.md"), "skip").unwrap();
        copy_all(&a, &b).unwrap();
        assert!(doc_path(&b, u).is_file());
        assert!(!b.join("readme.md").exists());
        assert!(doc_path(&a, u).is_file());
    }

    #[test]
    fn atomic_write_replaces_and_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("plan.mindmap");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        // 目標是資料夾時失敗，不留下暫存檔。
        let d = tmp.path().join("dir.mindmap");
        fs::create_dir(&d).unwrap();
        assert!(write_atomic(&d, b"x").is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }
}
