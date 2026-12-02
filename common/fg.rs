use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::{AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow},
    },
};

pub fn force(h: HWND) {
    if h.is_null() {
        return;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(u32::MAX);
        if SetForegroundWindow(h) == 0 || GetForegroundWindow() != h {
            let fg = GetForegroundWindow();
            let fg_tid = if fg.is_null() { 0 } else { GetWindowThreadProcessId(fg, std::ptr::null_mut()) };
            let my_tid = GetCurrentThreadId();
            let target_tid = GetWindowThreadProcessId(h, std::ptr::null_mut());
            let attached_fg = fg_tid != 0 && fg_tid != my_tid && AttachThreadInput(my_tid, fg_tid, 1) != 0;
            let attached_tgt = target_tid != 0 && target_tid != my_tid && target_tid != fg_tid && AttachThreadInput(my_tid, target_tid, 1) != 0;
            BringWindowToTop(h);
            SetForegroundWindow(h);
            SetFocus(h);
            if attached_tgt {
                AttachThreadInput(my_tid, target_tid, 0);
            }
            if attached_fg {
                AttachThreadInput(my_tid, fg_tid, 0);
            }
        } else {
            SetFocus(h);
        }
    }
}
