//! 浮動視窗的 Win32 設定：GPUI 在 Windows 上沒有替 `WindowKind::Floating` 設擁有者，這裡補上。

use gpui_kit::{App, Window};

/// 視窗代碼；只在 Windows 上有值。
pub fn hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// 設成 `owner` 的擁有視窗：一直在它上面、跟著它最小化、不佔工作列。要在顯示之前呼叫。
#[cfg(windows)]
pub fn set_owner(window: &Window, owner: Option<isize>) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWLP_HWNDPARENT, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_APPWINDOW,
    };
    let (Some(h), Some(owner)) = (hwnd(window), owner) else {
        return;
    };
    let h = HWND(h as *mut _);
    // SAFETY: 兩個代碼都來自還開著的視窗，只改擁有者與延伸樣式。
    unsafe {
        SetWindowLongPtrW(h, GWLP_HWNDPARENT, owner);
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, style & !(WS_EX_APPWINDOW.0 as isize));
    }
}

#[cfg(not(windows))]
pub fn set_owner(_: &Window, _: Option<isize>) {}

/// 把同一個程式的另一個視窗切到前面。不用 GPUI 的 `activate_window`：它會模擬按一下 Alt，
/// 主視窗會當成要開功能表。
#[cfg(windows)]
pub fn bring_to_front(window: &Window, cx: &mut App) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    let Some(h) = hwnd(window) else {
        return;
    };
    // 切換視窗會立刻送出啟用訊息，要等 GPUI 目前的更新結束。
    cx.spawn(async move |_| {
        // SAFETY: 視窗已經關掉時只會失敗。
        let _ = unsafe { SetForegroundWindow(HWND(h as *mut _)) };
    })
    .detach();
}

#[cfg(not(windows))]
pub fn bring_to_front(window: &Window, _: &mut App) {
    window.activate_window();
}
