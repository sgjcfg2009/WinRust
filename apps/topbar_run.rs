use super::*;

pub(crate) const WINRUST_KEY_TAG: usize = 0x5752_5354;

enum HookTask {
    DummyKey,
    RunBox,
    OpenFiles,
    ToggleDesktop,
    OpenSettings,
}

fn open_files() {
    use std::{path::PathBuf, process::{Command, Stdio}, sync::OnceLock};
    static EXE: OnceLock<PathBuf> = OnceLock::new();
    let exe = EXE.get_or_init(|| {
        let mine = std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join(r"plugin-launcher\bin\rust-explorer.exe"));
        let beside = std::env::current_exe().ok().map(|e| e.with_file_name("rust-explorer.exe"));
        let installed = std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join(r"rust-explorer\rust-explorer.exe"));
        [installed, mine, beside].into_iter().flatten().filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p))).max().map(|(_, p)| p).unwrap_or_else(|| "explorer.exe".into())
    });
    let _ = Command::new(exe).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

fn hook_worker() -> &'static std::sync::mpsc::Sender<HookTask> {
    static TX: std::sync::OnceLock<std::sync::mpsc::Sender<HookTask>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<HookTask>();
        std::thread::spawn(move || {
            unsafe {
                windows_sys::Win32::System::Threading::SetThreadPriority(
                    windows_sys::Win32::System::Threading::GetCurrentThread(),
                    windows_sys::Win32::System::Threading::THREAD_PRIORITY_ABOVE_NORMAL,
                );
            }
            while let Ok(task) = rx.recv() {
                unsafe {
                    match task {
                        HookTask::DummyKey => keys(&[0xE8]),
                        HookTask::RunBox => {
                            keys(&[0xE8]);
                            run_box();
                        }
                        HookTask::OpenFiles => open_files(),
                        HookTask::ToggleDesktop => winrust_common::desktop::toggle(),
                        HookTask::OpenSettings => winrust_common::settings::open("ms-settings:"),
                    }
                }
            }
        });
        tx
    })
}

pub(crate) fn queue_dummy_key() {
    let _ = hook_worker().send(HookTask::DummyKey);
}

pub(crate) fn run_dialog() {
    std::thread::spawn(|| unsafe {
        let sh = LoadLibraryW(wide("shell32.dll").as_ptr());
        if !sh.is_null() {
            if let Some(f) = GetProcAddress(sh, 61 as *const u8) {
                type RunFileDlg = unsafe extern "system" fn(HWND, HICON, *const u16, *const u16, *const u16, u32);
                std::mem::transmute::<_, RunFileDlg>(f)(null_mut(), null_mut(), null(), null(), null(), 0);
            }
            FreeLibrary(sh);
        }
    });
}

pub(crate) unsafe fn run_box() {
    let mut h: HWND = null_mut();
    EnumWindows(Some(find_launcher), &mut h as *mut _ as LPARAM);
    if h.is_null() {
        return run_dialog();
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, &mut pid);
    AllowSetForegroundWindow(pid);
    PostMessageW(h, WM_HOTKEY, 2, 0);
}

pub(crate) unsafe extern "system" fn kb_hook(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if n >= 0 {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        if k.dwExtraInfo == WINRUST_KEY_TAG {
            return CallNextHookEx(null_mut(), n, w, l);
        }
        let down = w == WM_KEYDOWN as usize || w == WM_SYSKEYDOWN as usize;
        let injected = k.flags & LLKHF_INJECTED != 0;
        let bar = BAR.load(Relaxed) as HWND;
        let exp_up = EXPLORER_UP.load(Relaxed);
        if !exp_up {
            let vol = match k.vkCode as u16 {
                VK_VOLUME_UP => Some(0),
                VK_VOLUME_DOWN => Some(1),
                VK_VOLUME_MUTE => Some(2),
                _ => None,
            };
            if let Some(v) = vol {
                if down {
                    PostMessageW(bar, VOLKEY, v, 0);
                }
                return 1;
            }
            if k.vkCode == VK_SNAPSHOT as u32 && injected {
                if down {
                    PostMessageW(bar, SNIP, 1, 0);
                }
                return 1;
            }
        }
        let held = |vk: u16| GetAsyncKeyState(vk as i32) < 0;
        let vk = k.vkCode;
        // Allow AltGr (synthetic LControl + RMenu) and external injected Alt+Tab (touchpads/mouse gestures),
        // while leaving physical Ctrl+Alt+Tab undisturbed.
        let physical_ctrl = held(VK_RCONTROL) || (held(VK_LCONTROL) && !held(VK_RMENU));
        if vk == VK_TAB as u32 && k.flags & LLKHF_ALTDOWN != 0 && !physical_ctrl {
            if down {
                SWITCHING.store(true, Relaxed);
                PostMessageW(bar, ALT_TAB, held(VK_SHIFT) as usize, 0);
            }
            return 1;
        }
        if SWITCHING.load(Relaxed) {
            let is_alt_vk = matches!(vk as u16, VK_LMENU | VK_RMENU | VK_MENU);
            if !is_alt_vk && !held(VK_MENU) {
                SWITCHING.store(false, Relaxed);
                PostMessageW(bar, ALT_UP, 0, 0);
            } else {
                if vk == VK_ESCAPE as u32 && down {
                    SWITCHING.store(false, Relaxed);
                    PostMessageW(bar, ALT_UP, 1, 0);
                    return 1;
                }
                if matches!(vk as u16, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_DELETE | VK_RETURN) {
                    if down {
                        match vk as u16 {
                            VK_LEFT | VK_UP => { PostMessageW(bar, ALT_TAB, 1, 0); }
                            VK_RIGHT | VK_DOWN => { PostMessageW(bar, ALT_TAB, 0, 0); }
                            VK_DELETE => { PostMessageW(bar, ALT_UP, 2, 0); }
                            _ => {
                                SWITCHING.store(false, Relaxed);
                                PostMessageW(bar, ALT_UP, 0, 0);
                                let _ = hook_worker().send(HookTask::DummyKey);
                            }
                        }
                    }
                    return 1;
                }
                if is_alt_vk && !down {
                    SWITCHING.store(false, Relaxed);
                    let _ = hook_worker().send(HookTask::DummyKey);
                    PostMessageW(bar, ALT_UP, 0, 0);
                }
            }
        }
        if !injected {
            if matches!(vk, 0x2C | 0x53 | 0x31..=0x39 | 0x20 | 0x52 | 0x09 | 0x58 | 0x25 | 0x27 | 0x44 | 0x45 | 0x49 | 0x73) {
                let win = held(VK_LWIN) || held(VK_RWIN);
                if !exp_up && win && held(VK_CONTROL) && !held(VK_MENU) && !held(VK_SHIFT) && matches!(vk as u16, 0x25 | 0x27 | 0x44 | 0x73) {
                    if down {
                        WIN_ALONE.store(false, Relaxed);
                        let _ = hook_worker().send(HookTask::DummyKey);
                        let act = match vk as u16 {
                            0x25 => 1,
                            0x44 => 2,
                            0x27 => 3,
                            _ => 4,
                        };
                        PostMessageW(bar, WIN_TAB, act, 0);
                    }
                    return 1;
                }
                let snip_key = !exp_up && vk == VK_SNAPSHOT as u32;
                let win_shift_s = vk == b'S' as u32 && down && win && held(VK_SHIFT);
                if snip_key || win_shift_s {
                    if down {
                        WIN_ALONE.store(false, Relaxed);
                        if win_shift_s {
                            let _ = hook_worker().send(HookTask::DummyKey);
                        }
                        PostMessageW(bar, SNIP, snip_key as usize, 0);
                    }
                    return 1;
                }
                if win && !held(VK_CONTROL) && !held(VK_MENU) {
                    let no_shift = !held(VK_SHIFT);
                    if (0x31..=0x39).contains(&vk) && no_shift {
                        if down {
                            WIN_ALONE.store(false, Relaxed);
                            let _ = hook_worker().send(HookTask::DummyKey);
                            PostMessageW(bar, WIN_NUM, vk as usize - 0x31, 0);
                        }
                        return 1;
                    }
                    if vk == VK_SPACE as u32 && (!exp_up || own_foreground()) {
                        if down {
                            WIN_ALONE.store(false, Relaxed);
                            let _ = hook_worker().send(HookTask::DummyKey);
                            PostMessageW(bar, NEXT_LANG, held(VK_SHIFT) as usize, 0);
                        }
                        return 1;
                    }
                    if no_shift && matches!(vk as u16, 0x44 | 0x45 | 0x49 | 0x52 | 0x09 | 0x58) {
                        if down {
                            WIN_ALONE.store(false, Relaxed);
                            match vk as u16 {
                                0x44 => { let _ = hook_worker().send(HookTask::ToggleDesktop); }
                                0x45 => { let _ = hook_worker().send(HookTask::OpenFiles); }
                                0x49 => { let _ = hook_worker().send(HookTask::OpenSettings); }
                                0x52 => { let _ = hook_worker().send(HookTask::RunBox); }
                                0x09 => {
                                    let _ = hook_worker().send(HookTask::DummyKey);
                                    PostMessageW(bar, WIN_TAB, 0, 0);
                                }
                                _ => {
                                    let _ = hook_worker().send(HookTask::DummyKey);
                                    PostMessageW(bar, WIN_X, 0, 0);
                                }
                            }
                        }
                        return 1;
                    }
                }
            }
            if vk == VK_LWIN as u32 || vk == VK_RWIN as u32 {
                if down {
                    if !WIN_ALONE.swap(true, Relaxed) {
                        let _ = hook_worker().send(HookTask::DummyKey);
                    }
                } else if WIN_ALONE.swap(false, Relaxed) {
                    PostMessageW(bar, WIN_START, 0, 0);
                }
            } else if down {
                WIN_ALONE.store(false, Relaxed);
            }
        }
    }
    CallNextHookEx(null_mut(), n, w, l)
}

