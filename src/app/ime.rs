//! 輸入法組字中「選取的字」：注音等輸入法在組字時可以用左右鍵選字，按空白鍵換字。
//! gpui 的文字框在組字時只畫游標、不畫選取，這裡直接向 IMM 查組字屬性，好在編輯框上補畫反白。
//!
//! 除錯：設定環境變數 `MINDMAP_IME_LOG=1` 後執行，組字狀態每次改變都會附加一行到 `%TEMP%\mindmap-ime.log`。

use std::ops::Range;

/// 向 IMM 查到的組字狀態。
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Snapshot {
    /// 組字字串（UTF-16）。
    pub comp: Vec<u16>,
    /// 每個 UTF-16 單位的組字屬性（ATTR_INPUT = 0、TARGET_CONVERTED = 1、CONVERTED = 2、TARGET_NOTCONVERTED = 3）。
    pub attrs: Vec<u8>,
    /// 組字游標位置（UTF-16）。
    pub cursor: i32,
    /// 子句邊界（UTF-16 位置）。
    pub clauses: Vec<u32>,
}

const ATTR_TARGET_CONVERTED: u8 = 1;
const ATTR_CONVERTED: u8 = 2;
const ATTR_TARGET_NOTCONVERTED: u8 = 3;

impl Snapshot {
    /// 輸入法正在選字的那段，以 UTF-16 計、相對組字字串開頭。
    ///
    /// 有標出目標子句的輸入法用目標子句（整段都是目標時不反白，免得打字時整段一直是反白的）。
    /// Microsoft 注音不標目標子句，所有已轉換的字屬性都是 CONVERTED，左右鍵只移動組字游標：
    /// 游標不在最後面時，游標後面那個已轉換的字就是選到的字（按空白鍵換的就是它）。
    pub fn target(&self) -> Option<Range<usize>> {
        let is_target = |a: &u8| *a == ATTR_TARGET_CONVERTED || *a == ATTR_TARGET_NOTCONVERTED;
        if let Some(start) = self.attrs.iter().position(is_target) {
            let end = self.attrs.iter().rposition(is_target)? + 1;
            return (end - start < self.attrs.len()).then_some(start..end);
        }
        let at = usize::try_from(self.cursor).ok()?;
        if at >= self.comp.len() || self.attrs.get(at) != Some(&ATTR_CONVERTED) {
            return None;
        }
        // 擴充平面的字佔兩個 UTF-16 單位。
        let len = if (0xD800..0xDC00).contains(&self.comp[at]) {
            2
        } else {
            1
        };
        Some(at..(at + len).min(self.comp.len()))
    }
}

/// 目前焦點視窗的組字狀態；沒有在組字時為 None。
#[cfg(windows)]
pub fn snapshot() -> Option<Snapshot> {
    use windows::Win32::UI::Input::Ime::HIMC;
    use windows::Win32::UI::Input::Ime::{
        GCS_COMPATTR, GCS_COMPCLAUSE, GCS_COMPSTR, GCS_CURSORPOS, IME_COMPOSITION_STRING,
        ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;

    unsafe fn bytes(himc: HIMC, kind: IME_COMPOSITION_STRING) -> Vec<u8> {
        let len = unsafe { ImmGetCompositionStringW(himc, kind, None, 0) };
        if len <= 0 {
            return Vec::new();
        }
        let mut buf = vec![0u8; len as usize];
        let got = unsafe {
            ImmGetCompositionStringW(himc, kind, Some(buf.as_mut_ptr().cast()), len as u32)
        };
        buf.truncate(got.max(0) as usize);
        buf
    }

    unsafe {
        let hwnd = GetFocus();
        if hwnd.is_invalid() {
            return None;
        }
        let himc = ImmGetContext(hwnd);
        if himc.is_invalid() {
            return None;
        }
        let comp: Vec<u16> = bytes(himc, GCS_COMPSTR)
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let snap = Snapshot {
            attrs: bytes(himc, GCS_COMPATTR),
            cursor: ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0),
            clauses: bytes(himc, GCS_COMPCLAUSE)
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect(),
            comp,
        };
        let _ = ImmReleaseContext(hwnd, himc);
        (!snap.comp.is_empty()).then_some(snap)
    }
}

#[cfg(not(windows))]
pub fn snapshot() -> Option<Snapshot> {
    None
}

thread_local! {
    static LAST_LOGGED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// 有設定 `MINDMAP_IME_LOG` 時，組字狀態改變就附加一行到 `%TEMP%\mindmap-ime.log`。
pub fn log(snap: Option<&Snapshot>, marked: Option<&Range<usize>>, rects: usize) {
    if std::env::var_os("MINDMAP_IME_LOG").is_none() {
        return;
    }
    let line = match snap {
        Some(s) => format!(
            "comp={:?} attrs={:?} cursor={} clauses={:?} target={:?} marked={:?} rects={}",
            String::from_utf16_lossy(&s.comp),
            s.attrs,
            s.cursor,
            s.clauses,
            s.target(),
            marked,
            rects
        ),
        None => format!("no composition (marked={marked:?})"),
    };
    let changed = LAST_LOGGED.with(|l| {
        let mut l = l.borrow_mut();
        if l.as_deref() == Some(line.as_str()) {
            return false;
        }
        *l = Some(line.clone());
        true
    });
    if changed {
        use std::io::Write;
        let path = std::env::temp_dir().join("mindmap-ime.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "{} {line}", chrono::Local::now().format("%H:%M:%S%.3f"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Snapshot;

    fn snap(attrs: &[u8]) -> Snapshot {
        Snapshot {
            comp: vec![0x4e00; attrs.len()],
            attrs: attrs.to_vec(),
            cursor: attrs.len() as i32,
            ..Default::default()
        }
    }

    fn at(attrs: &[u8], cursor: i32) -> Snapshot {
        Snapshot {
            cursor,
            ..snap(attrs)
        }
    }

    /// Microsoft 注音：沒有目標子句，用組字游標決定選到的字。
    #[test]
    fn target_follows_cursor_without_target_clause() {
        // 打字中，游標在最後面：不反白。
        assert_eq!(at(&[2, 2, 2, 2], 4).target(), None);
        // 按 ← 之後：游標後面那個字。
        assert_eq!(at(&[2, 2, 2, 2], 3).target(), Some(3..4));
        assert_eq!(at(&[2, 2, 2, 2], 0).target(), Some(0..1));
        // 游標後面是還沒轉換的注音符號：不反白。
        assert_eq!(at(&[2, 0, 0], 1).target(), None);
    }

    #[test]
    fn target_is_the_partial_target_clause() {
        assert_eq!(snap(&[2, 1, 2]).target(), Some(1..2));
        assert_eq!(snap(&[0, 0, 3, 3]).target(), Some(2..4));
        assert_eq!(snap(&[0, 0, 0]).target(), None);
        // 整段都是目標：不反白。
        assert_eq!(snap(&[1, 1]).target(), None);
    }
}
