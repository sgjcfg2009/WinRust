#![windows_subsystem = "windows"]
use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND},
    System::Threading::{CreateEventW, OpenProcess, WaitForMultipleObjects, WaitForSingleObject},
    UI::{
        Input::KeyboardAndMouse::{MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey},
        Shell::ShellExecuteW,
        WindowsAndMessaging::*,
    },
};

const TOPBAR_CLS: [u16; 7] = [b't' as u16, b'o' as u16, b'p' as u16, b'b' as u16, b'a' as u16, b'r' as u16, 0];
const PROGMAN_CLS: [u16; 8] = [b'P' as u16, b'r' as u16, b'o' as u16, b'g' as u16, b'm' as u16, b'a' as u16, b'n' as u16, 0];
const RS_DESKTOP_TITLE: [u16; 11] = [b'r' as u16, b's' as u16, b'-' as u16, b'd' as u16, b'e' as u16, b's' as u16, b'k' as u16, b't' as u16, b'o' as u16, b'p' as u16, 0];

const WINLOGON: &str = r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const INI_BOOT_SHELL: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\IniFileMapping\system.ini\boot";
const INI_USR_SHELL: &str = r"USR:Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const INI_SYS_SHELL: &str = r"SYS:Microsoft\Windows NT\CurrentVersion\Winlogon";
const NO_WINDOW: u32 = 0x0800_0000;

fn find_ic(s: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    s.as_bytes().windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn contains_ic(s: &str, needle: &str) -> bool {
    if needle.is_ascii() {
        winrust_common::contains_ascii_ci(s, needle)
    } else {
        find_ic(s, needle).is_some()
    }
}

use winrust_common::with_wide;

fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    c.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(NO_WINDOW);
    c
}

#[cfg(test)]
fn parse_run(out: &str) -> Vec<String> {
    parse_run_named(out).into_iter().map(|(_, c)| c).collect()
}

#[cfg(test)]
fn parse_run_named(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (n, v) = l.split_once("    REG_EXPAND_SZ").or_else(|| l.split_once("    REG_SZ"))?;
            Some((n.trim().to_string(), v.trim().to_string())).filter(|(_, v)| !v.is_empty())
        })
        .collect()
}

#[cfg(test)]
fn parse_disabled(out: &str) -> std::collections::HashSet<String> {
    out.lines()
        .filter_map(|l| {
            let (n, v) = l.split_once("    REG_BINARY")?;
            let first = u8::from_str_radix(v.trim().get(..2)?, 16).ok()?;
            (first & 1 == 1).then(|| n.trim().to_lowercase())
        })
        .collect()
}

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

fn split_reg_root(path: &str) -> Option<(windows_sys::Win32::System::Registry::HKEY, &str)> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let (root, sub) = path.split_once('\\').unwrap_or((path, ""));
    if root.eq_ignore_ascii_case("HKLM") || root.eq_ignore_ascii_case("HKEY_LOCAL_MACHINE") {
        Some((HKEY_LOCAL_MACHINE, sub))
    } else if root.eq_ignore_ascii_case("HKCU") || root.eq_ignore_ascii_case("HKEY_CURRENT_USER") {
        Some((HKEY_CURRENT_USER, sub))
    } else {
        None
    }
}

fn reg_enum_strings(path: &str) -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::*;
    let Some((root, sub)) = split_reg_root(path) else { return Vec::new() };
    let mut out = Vec::new();
    with_wide(sub, |sub_p| unsafe {
        let mut hk = ptr::null_mut();
        if RegOpenKeyExW(root, sub_p, 0, KEY_READ, &mut hk) != 0 {
            return;
        }
        let mut idx = 0u32;
        let mut name = [0u16; 260];
        let mut data = [0u8; 4096];
        loop {
            let mut nlen = name.len() as u32;
            let mut dlen = data.len() as u32;
            let mut ty = 0u32;
            let rc = RegEnumValueW(hk, idx, name.as_mut_ptr(), &mut nlen, ptr::null_mut(), &mut ty, data.as_mut_ptr(), &mut dlen);
            if rc == 259 {
                break;
            }
            idx += 1;
            if rc != 0 || (ty != REG_SZ && ty != REG_EXPAND_SZ) || dlen < 2 {
                continue;
            }
            let units: Vec<u16> = data[..dlen as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let used = units.iter().position(|&c| c == 0).unwrap_or(units.len());
            let val = String::from_utf16_lossy(&units[..used]).trim().to_string();
            if !val.is_empty() {
                let n = String::from_utf16_lossy(&name[..nlen as usize]).trim().to_string();
                out.push((n, val));
            }
        }
        RegCloseKey(hk);
    });
    out
}

fn reg_enum_disabled(path: &str) -> std::collections::HashSet<String> {
    use windows_sys::Win32::System::Registry::*;
    let mut out = std::collections::HashSet::new();
    let Some((root, sub)) = split_reg_root(path) else { return out };
    with_wide(sub, |sub_p| unsafe {
        let mut hk = ptr::null_mut();
        if RegOpenKeyExW(root, sub_p, 0, KEY_READ, &mut hk) != 0 {
            return;
        }
        let mut idx = 0u32;
        let mut name = [0u16; 260];
        let mut data = [0u8; 64];
        loop {
            let mut nlen = name.len() as u32;
            let mut dlen = data.len() as u32;
            let mut ty = 0u32;
            let rc = RegEnumValueW(hk, idx, name.as_mut_ptr(), &mut nlen, ptr::null_mut(), &mut ty, data.as_mut_ptr(), &mut dlen);
            if rc == 259 {
                break;
            }
            idx += 1;
            if rc == 0 && ty == REG_BINARY && dlen >= 1 && (data[0] & 1 == 1) {
                out.insert(String::from_utf16_lossy(&name[..nlen as usize]).trim().to_lowercase());
            }
        }
        RegCloseKey(hk);
    });
    out
}

fn expand_env_vars(cmd: &str) -> Option<String> {
    let mut c = cmd.trim().to_string();
    let mut off = 0usize;
    while let Some(rel_a) = c[off..].find('%') {
        let a = off + rel_a;
        let Some(b) = c[a + 1..].find('%') else { break };
        let key = &c[a + 1..a + 1 + b];
        if let Ok(val) = std::env::var(key) {
            c.replace_range(a..=a + b + 1, &val);
            off = a + val.len();
        } else {
            return None;
        }
    }
    Some(c)
}

fn split_autostart_cmd(cmd: &str) -> Option<(String, String)> {
    let c = expand_env_vars(cmd)?;
    let (exe, rest) = if let Some(after) = c.strip_prefix('"') {
        let end = after.find('"')?;
        (after[..end].to_string(), after[end + 1..].trim().to_string())
    } else {
        let mut pos = 0usize;
        let mut found = None;
        while let Some(rel) = find_ic(&c[pos..], ".exe") {
            let idx = pos + rel + 4;
            let next_ok = c[idx..].chars().next().is_none_or(char::is_whitespace);
            if next_ok {
                found = Some((c[..idx].to_string(), c[idx..].trim().to_string()));
                break;
            }
            pos += rel + 4;
        }
        found?
    };
    exe.get(exe.len().saturating_sub(4)..).is_some_and(|e| e.eq_ignore_ascii_case(".exe")).then_some((exe, rest))
}

fn exe_path(cmd: &str) -> Option<String> {
    split_autostart_cmd(cmd).map(|(exe, _)| exe)
}

fn autostart() -> Vec<String> {
    let mut v = vec![];
    let runs = [
        (r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run", format!(r"HKLM\{APPROVED}\Run")),
        (r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", format!(r"HKLM\{APPROVED}\Run32")),
        (r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", format!(r"HKCU\{APPROVED}\Run")),
    ];
    for (key, approved) in runs {
        let disabled = reg_enum_disabled(&approved);
        v.extend(
            reg_enum_strings(key)
                .into_iter()
                .filter(|(n, _)| !disabled.contains(&n.to_lowercase()))
                .map(|(_, c)| c),
        );
    }
    let dirs = [
        (std::env::var("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Startup")), format!(r"HKCU\{APPROVED}\StartupFolder")),
        (std::env::var("ProgramData").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\StartUp")), format!(r"HKLM\{APPROVED}\StartupFolder")),
    ];
    for (d, approved) in dirs {
        let Ok(d) = d else { continue };
        let disabled = reg_enum_disabled(&approved);
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name == "desktop.ini" || disabled.contains(&name) {
                continue;
            }
            v.push(format!("\"{}\"", e.path().display()));
        }
    }
    let mut seen = std::collections::HashSet::new();
    v.retain(|c| !contains_ic(c, "rs-shell") && !contains_ic(c, r"\topbar\") && seen.insert(c.to_lowercase()));
    v.retain(|c| exe_path(c).is_none_or(|p| std::path::Path::new(&p).exists()));
    v
}

fn launch_autostart_entry(c: &str) {
    if let Some((exe, args)) = split_autostart_cmd(c) {
        if std::path::Path::new(&exe).is_file() {
            let mut cmd = quiet(&exe);
            if !args.is_empty() {
                cmd.raw_arg(&args);
            }
            let r = cmd.spawn();
            log(&format!("start exe {exe} -> {:?}", r.map(|_| ())));
            return;
        }
    }
    let expanded = expand_env_vars(c).unwrap_or_else(|| c.trim().to_string());
    let target = expanded.trim().trim_matches('"');
    if target.is_empty() {
        return;
    }
    let r = with_wide("open", |verb| {
        with_wide(target, |file| unsafe { ShellExecuteW(ptr::null_mut(), verb, file, ptr::null(), ptr::null(), SW_SHOWNORMAL) as isize })
    });
    log(&format!("shellexec {target} -> ok={}", r > 32));
}

fn dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}

fn find_exe(name: &str) -> PathBuf {
    let own = dir().join(name);
    if own.exists() {
        return own;
    }
    PathBuf::from(std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into())).join("topbar").join(name)
}

fn bar_hwnd() -> HWND {
    unsafe { FindWindowW(TOPBAR_CLS.as_ptr(), std::ptr::null()) }
}
fn bar_up() -> bool {
    !bar_hwnd().is_null()
}

fn hwnd_proc(h: HWND) -> HANDLE {
    if h.is_null() {
        return ptr::null_mut();
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    if pid == 0 {
        return ptr::null_mut();
    }
    unsafe { OpenProcess(0x0010_0000, 0, pid) }
}

fn ensure_arw_hide() {
    let mut mm = MINIMIZEDMETRICS { cbSize: size_of::<MINIMIZEDMETRICS>() as u32, iWidth: 0, iHorzGap: 0, iVertGap: 0, iArrange: ARW_HIDE as i32 };
    unsafe { SystemParametersInfoW(SPI_SETMINIMIZEDMETRICS, mm.cbSize, &mut mm as *mut _ as _, 0) };
}

fn to_bmp(src: &str, dst: &std::path::Path) {
    use windows_sys::{Win32::Graphics::GdiPlus::*, core::GUID};
    const BMP: GUID = GUID { data1: 0x557C_F400, data2: 0x1A04, data3: 0x11D3, data4: [0x9A, 0x73, 0x00, 0x00, 0xF8, 0x1E, 0xF3, 0x2E] };
    unsafe {
        let (mut token, mut input): (usize, GdiplusStartupInput) = (0, std::mem::zeroed());
        input.GdiplusVersion = 1;
        if GdiplusStartup(&mut token, &input, ptr::null_mut()) != 0 {
            return;
        }
        let mut img = ptr::null_mut();
        let loaded = with_wide(src, |w| GdipLoadImageFromFile(w, &mut img));
        if loaded == 0 {
            with_wide(&dst.to_string_lossy(), |w| {
                GdipSaveImageToFile(img, w, &BMP, ptr::null());
            });
            GdipDisposeImage(img);
        }
        GdiplusShutdown(token);
    }
}

fn wallpaper_value() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = with_wide(r"Control Panel\Desktop", |sub| {
        with_wide("WallPaper", |val| unsafe {
            RegGetValueW(HKEY_CURRENT_USER, sub, val, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ, ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
        })
    });
    if r != 0 {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n])).filter(|s| !s.trim().is_empty())
}

fn wallpaper_source() -> Option<PathBuf> {
    let transcoded = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Themes\TranscodedWallpaper"));
    wallpaper_value().map(PathBuf::from).into_iter().chain(transcoded).find(|p| p.is_file())
}

fn bmp_copy() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("rs-shell").join("wallpaper.bmp"))
}

fn refresh_wallpaper_cache() -> bool {
    let Some(src) = wallpaper_source() else { return false };
    if src.extension().is_some_and(|e| e.eq_ignore_ascii_case("bmp")) {
        return false;
    }
    let Some(bmp) = bmp_copy() else { return false };
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if !bmp.is_file() || modified(&bmp) < modified(&src) {
        if let Some(parent) = bmp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&bmp);
        to_bmp(&src.to_string_lossy(), &bmp);
        if bmp.is_file() {
            with_wide(&bmp.to_string_lossy(), |w| unsafe {
                SystemParametersInfoW(0x14, 0, w as _, 0);
            });
            let desk = unsafe { FindWindowW(PROGMAN_CLS.as_ptr(), RS_DESKTOP_TITLE.as_ptr()) };
            if !desk.is_null() {
                unsafe { PostMessageW(desk, WM_SETTINGCHANGE, SPI_SETDESKWALLPAPER as usize, 0) };
            }
            return true;
        }
    }
    false
}

fn log(msg: &str) {
    winrust_common::log("rs-shell", msg);
}

fn trigger_task_or_spawn(task_name: &str, exe: &PathBuf) -> Option<Child> {
    if !winrust_common::proc::elevated()
        && winrust_common::reg::exists(&format!(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Schedule\TaskCache\Tree\{task_name}"), None)
    {
        if quiet("schtasks").args(["/run", "/tn", task_name]).status().is_ok_and(|s| s.success()) {
            log(&format!("{task_name} triggered via scheduled task"));
            return None;
        }
    }
    let r = quiet(exe).spawn();
    log(&format!("{task_name} spawn -> {:?}", r.as_ref().map(|_| ())));
    r.ok()
}

fn run_shell() {
    log("start (direct shell)");
    ensure_arw_hide();
    winrust_common::settings::mark_autostart_done();

    let ev_desk = with_wide("Local\\WinRust-DesktopReady", |w| unsafe { CreateEventW(ptr::null(), 1, 0, w) });
    let ev_bar = with_wide("Local\\WinRust-BarReady", |w| unsafe { CreateEventW(ptr::null(), 1, 0, w) });

    let bar_exe = find_exe("topbar.exe");
    let has_bar = bar_exe.exists();
    let (bar_tx, bar_rx) = std::sync::mpsc::channel();
    if has_bar && !bar_up() {
        let be = bar_exe.clone();
        thread::spawn(move || {
            let _ = bar_tx.send(trigger_task_or_spawn("topbar", &be));
        });
    } else {
        let _ = bar_tx.send(None);
    }

    let hotkeys = find_exe("reshell.exe");
    if hotkeys.exists() && winrust_common::proc::pids("reshell.exe").is_empty() {
        let hk = hotkeys.clone();
        thread::spawn(move || {
            let _ = trigger_task_or_spawn("reshell", &hk);
        });
    }

    let desktop = dir().join("rust-explorer.exe");
    let has_desk = desktop.exists();
    let desktop_up = || unsafe { !FindWindowW(PROGMAN_CLS.as_ptr(), RS_DESKTOP_TITLE.as_ptr()).is_null() };
    if has_desk && !desktop_up() {
        log(&format!("desktop spawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ())));
    }

    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(1500) {
        let desk_ready = !has_desk
            || (!ev_desk.is_null() && unsafe { WaitForSingleObject(ev_desk, 0) } == 0)
            || desktop_up();
        let bar_ready = !has_bar
            || (!ev_bar.is_null() && unsafe { WaitForSingleObject(ev_bar, 0) } == 0)
            || bar_up();
        if desk_ready && bar_ready {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    if !ev_desk.is_null() {
        unsafe { CloseHandle(ev_desk) };
    }
    if !ev_bar.is_null() {
        unsafe { CloseHandle(ev_bar) };
    }

    winrust_common::signal_shell_ready();
    log(&format!("shell ready signaled in {} ms", t0.elapsed().as_millis()));

    thread::spawn(move || {
        winrust_common::set_background_io_thread();
        let wp = thread::spawn(refresh_wallpaper_cache);
        thread::sleep(Duration::from_millis(250));
        let list = autostart();
        log(&format!("autostart: {} entries", list.len()));
        for c in list {
            launch_autostart_entry(&c);
        }
        let _ = wp.join();
    });

    thread::spawn(move || {
        let bar_child = bar_rx.recv_timeout(Duration::from_secs(2)).ok().flatten();
        supervise(bar_child);
    });
    hotkey_loop();
}

fn hotkey_loop() {
    let has_reshell = find_exe("reshell.exe").exists();
    unsafe {
        if !has_reshell {
            RegisterHotKey(ptr::null_mut(), 1, MOD_WIN | MOD_NOREPEAT, 'D' as u32);
            RegisterHotKey(ptr::null_mut(), 2, MOD_WIN | MOD_NOREPEAT, 'E' as u32);
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, ptr::null_mut(), 0, 0) > 0 {
            match (m.message == WM_HOTKEY).then_some(m.wParam) {
                Some(1) => winrust_common::desktop::toggle(),
                Some(2) => {
                    let fm = dir().join("rust-explorer.exe");
                    let _ = quiet(if fm.exists() { fm } else { "explorer.exe".into() }).spawn();
                }
                _ => {}
            }
        }
        if !has_reshell {
            UnregisterHotKey(ptr::null_mut(), 1);
            UnregisterHotKey(ptr::null_mut(), 2);
        }
    }
}

fn supervise(mut bar_child: Option<Child>) {
    let bar_exe = find_exe("topbar.exe");
    let has_bar = bar_exe.exists();
    let desktop = dir().join("rust-explorer.exe");
    let has_desk = desktop.exists();
    let desktop_hwnd = || unsafe { FindWindowW(PROGMAN_CLS.as_ptr(), RS_DESKTOP_TITLE.as_ptr()) };
    let (mut starts, mut since, mut dmiss) = (0u32, Instant::now(), 0u32);
    loop {
        if let Some(mut c) = bar_child.take() {
            if !bar_up() {
                let _ = c.wait();
            }
        }
        let bar = if has_bar { bar_hwnd() } else { ptr::null_mut() };
        let desk = if has_desk { desktop_hwnd() } else { ptr::null_mut() };
        let mut handles: [HANDLE; 2] = [ptr::null_mut(); 2];
        let mut count = 0u32;
        let hb = hwnd_proc(bar);
        if !hb.is_null() {
            handles[count as usize] = hb;
            count += 1;
        }
        let hd = hwnd_proc(desk);
        if !hd.is_null() {
            handles[count as usize] = hd;
            count += 1;
        }
        if (!has_bar || !bar.is_null()) && (!has_desk || !desk.is_null()) && count > 0 {
            unsafe {
                WaitForMultipleObjects(count, handles.as_ptr(), 0, 0xFFFF_FFFF);
                for h in &handles[..count as usize] {
                    CloseHandle(*h);
                }
            }
            thread::sleep(Duration::from_millis(100));
            continue;
        }
        for h in &handles[..count as usize] {
            unsafe { CloseHandle(*h) };
        }
        thread::sleep(Duration::from_millis(1200));

        if has_desk && desktop_hwnd().is_null() && !winrust_common::settings::explorer_lent() {
            dmiss += 1;
            if dmiss >= 2 {
                log(&format!("desktop respawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ())));
                dmiss = 0;
            }
        } else {
            dmiss = 0;
        }

        if !has_bar || bar_up() {
            continue;
        }
        if since.elapsed() > Duration::from_secs(120) {
            (starts, since) = (0, Instant::now());
        }
        starts += 1;
        if starts > 3 {
            let _ = quiet(&bar_exe).arg("--restore").status();
            let _ = quiet("explorer.exe").spawn();
            std::process::exit(0);
        }
        bar_child = trigger_task_or_spawn("topbar", &bar_exe);
        if bar_child.is_none() && !bar_up() {
            match quiet(&bar_exe).spawn() {
                Ok(c) => bar_child = Some(c),
                Err(_) => {
                    let _ = quiet(&bar_exe).arg("--restore").status();
                    let _ = quiet("explorer.exe").spawn();
                    std::process::exit(0);
                }
            }
        }
    }
}

fn replace_on() -> bool {
    winrust_common::reg::get_dword(r"HKCU\Software\rs-shell", "ReplaceExplorer") == Some(1)
}

fn kill_shell_explorer() {
    winrust_common::proc::kill_shell_explorers();
    log("explorer shell stopped");
}

const AUTOSTART_GRACE: Duration = Duration::from_secs(90);

fn startup_run() -> bool {
    let mut sid = 0;
    unsafe { windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(std::process::id(), &mut sid) };
    let k = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\SessionInfo\{sid}");
    ["RunStuffHasBeenRun", "StartupHasBeenRun"].iter().all(|n| winrust_common::reg::exists(&format!(r"{k}\{n}"), None))
}

fn expected_autostart(list: &[String]) -> (Vec<String>, usize) {
    let exes: Vec<String> = list
        .iter()
        .filter_map(|c| {
            if let Some(i) = find_ic(c, "--processstart") {
                let app = c[i + "--processstart".len()..].trim_start().trim_start_matches('"');
                return app.split(['"', ' ']).next().filter(|a| a.get(a.len().saturating_sub(4)..).is_some_and(|e| e.eq_ignore_ascii_case(".exe"))).map(str::to_lowercase);
            }
            exe_path(c).and_then(|p| std::path::Path::new(&p).file_name().map(|n| n.to_string_lossy().to_lowercase()))
        })
        .collect();
    let untracked = list.len() - exes.len();
    (exes, untracked)
}

fn missing_autostart<'a>(expected: &'a [String], running: &[(u32, String)]) -> Vec<&'a str> {
    expected.iter().filter(|e| !running.iter().any(|(_, n)| n.eq_ignore_ascii_case(e))).map(String::as_str).collect()
}

fn may_end_explorer(markers: bool, since_start: Duration, all_running: bool, untracked: usize) -> bool {
    let settle = Duration::from_secs(if untracked > 0 { 30 } else { 15 });
    markers || since_start >= AUTOSTART_GRACE || (all_running && since_start >= settle)
}

fn start_shell_explorer() {
    let r = winrust_common::proc::start_shell_explorer();
    log(&format!("explorer shell started -> {:?}", r.map(|_| ())));
}

fn overlay() {
    let replace = replace_on();
    log(&format!("overlay start (replace explorer: {replace})"));
    ensure_arw_hide();
    winrust_common::wait_shell_ready();
    let desktop = dir().join("rust-explorer.exe");
    let up = || unsafe { !FindWindowW(PROGMAN_CLS.as_ptr(), RS_DESKTOP_TITLE.as_ptr()).is_null() };
    if desktop.exists() && !up() {
        log(&format!("desktop spawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ())));
    }
    let bar_exe = find_exe("topbar.exe");
    let has_bar = bar_exe.exists();
    if has_bar && !bar_up() {
        let be = bar_exe.clone();
        thread::spawn(move || {
            let _ = trigger_task_or_spawn("topbar", &be);
        });
    }
    let hk = find_exe("reshell.exe");
    if hk.exists() && winrust_common::proc::pids("reshell.exe").is_empty() {
        thread::spawn(move || {
            let _ = trigger_task_or_spawn("reshell", &hk);
        });
    }
    thread::spawn(|| {
        winrust_common::set_background_io_thread();
        refresh_wallpaper_cache();
    });
    if replace {
        thread::spawn(move || overlay_watch(replace, has_bar, desktop, up));
        hotkey_loop();
    } else {
        overlay_watch(replace, has_bar, desktop, up);
    }
}

fn overlay_watch(replace: bool, has_bar: bool, desktop: PathBuf, up: impl Fn() -> bool) {
    let has_desk = desktop.exists();
    let bar_exe = find_exe("topbar.exe");
    let (mut starts, mut misses, mut dmiss, mut stable, mut killed) = (0, 0, 0, 0, false);
    let began = Instant::now();
    let (expected, untracked) = if replace { expected_autostart(&autostart()) } else { (vec![], 0) };
    if replace {
        log(&format!("autostart to wait for: {} exe(s) {:?}, {} other entr(ies)", expected.len(), expected, untracked));
    }
    loop {
        if !replace || killed {
            let bar = if has_bar { bar_hwnd() } else { ptr::null_mut() };
            let desk = if has_desk { unsafe { FindWindowW(PROGMAN_CLS.as_ptr(), RS_DESKTOP_TITLE.as_ptr()) } } else { ptr::null_mut() };
            let mut handles: [HANDLE; 2] = [ptr::null_mut(); 2];
            let mut count = 0u32;
            let hb = hwnd_proc(bar);
            if !hb.is_null() {
                handles[count as usize] = hb;
                count += 1;
            }
            let hd = hwnd_proc(desk);
            if !hd.is_null() {
                handles[count as usize] = hd;
                count += 1;
            }
            if (!has_bar || !bar.is_null()) && (!has_desk || !desk.is_null()) && count > 0 {
                unsafe {
                    WaitForMultipleObjects(count, handles.as_ptr(), 0, 0xFFFF_FFFF);
                    for h in &handles[..count as usize] {
                        CloseHandle(*h);
                    }
                }
                continue;
            }
            for h in &handles[..count as usize] {
                unsafe { CloseHandle(*h) };
            }
        }
        thread::sleep(Duration::from_secs(if !replace || killed { 5 } else { 3 }));
        if replace && !killed {
            stable = if (!has_bar || bar_up()) && (!has_desk || up()) { stable + 1 } else { 0 };
            if stable >= 3 {
                let procs = winrust_common::proc::list();
                let missing = missing_autostart(&expected, &procs);
                let markers = startup_run();
                if may_end_explorer(markers, began.elapsed(), missing.is_empty(), untracked) {
                    log(&format!("autostart done (markers: {markers}, after {} s, not running: {missing:?})", began.elapsed().as_secs()));
                    kill_shell_explorer();
                    killed = true;
                }
            }
        }
        let lent = || winrust_common::settings::explorer_lent() || (replace && killed && !winrust_common::proc::shell_explorers().is_empty());
        dmiss = if has_desk && !up() && !lent() { dmiss + 1 } else { 0 };
        if dmiss >= 2 {
            log(&format!("desktop respawn -> {:?}", quiet(&desktop).arg("--desktop").spawn().map(|_| ())));
            dmiss = 0;
        }
        if !has_bar || bar_up() {
            misses = 0;
            continue;
        }
        misses += 1;
        if misses < 2 {
            continue;
        }
        starts += 1;
        let respawned = if starts <= 3 { let _ = trigger_task_or_spawn("topbar", &bar_exe); bar_up() || starts < 3 } else { false };
        if starts > 3 || (!respawned && !bar_exe.exists()) {
            let _ = quiet(&bar_exe).arg("--restore").status();
            if replace {
                start_shell_explorer();
            }
            log("overlay: topbar keeps dying, system shell restored");
            return;
        }
        misses = 0;
    }
}

fn bootstrap() -> bool {
    let Ok(base) = std::env::var("LOCALAPPDATA") else { return false };
    let real = PathBuf::from(base).join(r"plugin-launcher\bin\rs-shell.exe");
    let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    if !real.exists() || real.canonicalize().ok() == me {
        return false;
    }
    let t = Instant::now();
    match quiet(&real).spawn() {
        Ok(mut child) => {
            log(&format!("loader: started {}", real.display()));
            let _ = child.wait();
            t.elapsed() > Duration::from_secs(3)
        }
        Err(e) => {
            log(&format!("loader: cannot start {}: {e}", real.display()));
            false
        }
    }
}

fn main() {
    winrust_common::install_panic_hook("rs-shell");
    winrust_common::reg::heal_folder_verb_override();
    let a: Vec<String> = std::env::args().skip(1).collect();
    if !a.is_empty() && a.first().map(String::as_str) != Some("--overlay") {
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
    }
    let code = match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {
            if !bootstrap() {
                run_shell();
            }
            0
        }
        ["--overlay"] => {
            overlay();
            0
        }
        ["--dry-run"] => {
            println!("wallpaper: {:?}", wallpaper_value());
            autostart().iter().for_each(|c| println!("autostart: {c}"));
            let bar = find_exe("topbar.exe");
            println!("topbar: {} ({})", bar.display(), if bar.exists() { "found" } else { "MISSING" });
            println!("explorer ran this session's autostart: {}", startup_run());
            0
        }
        ["--enable"] => {
            let exe = std::env::current_exe().unwrap_or_default();
            if !find_exe("topbar.exe").exists() {
                eprintln!("refusing: topbar.exe is not next to {} (no bar = no way to launch anything)", exe.display());
                1
            } else {
                let ini_ok = winrust_common::reg::set_str(INI_BOOT_SHELL, Some("Shell"), INI_USR_SHELL);
                let usr_ok = winrust_common::reg::set_str(WINLOGON, Some("Shell"), &format!("\"{}\"", exe.display()));
                if ini_ok && usr_ok {
                    println!("done: you get rs-shell instead of explorer at the next sign-in.\nundo: rs-shell --disable");
                    0
                } else {
                    eprintln!("registry update failed (run as administrator to set IniFileMapping)");
                    1
                }
            }
        }
        ["--disable"] => {
            let _ = winrust_common::reg::delete_value(WINLOGON, Some("Shell"));
            let _ = winrust_common::reg::set_str(INI_BOOT_SHELL, Some("Shell"), INI_SYS_SHELL);
            println!("done: normal shell at the next sign-in");
            0
        }
        _ => {
            eprintln!("usage: rs-shell [--enable | --disable | --dry-run]");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::{exe_path, may_end_explorer, parse_run, to_bmp};
    use std::time::Duration;
    #[test]
    fn converts_a_jpeg_to_bmp() {
        let src = r"C:\Windows\Web\Wallpaper\Windows\img0.jpg";
        if !std::path::Path::new(src).is_file() {
            return;
        }
        let dst = std::env::temp_dir().join("rs-shell-test.bmp");
        let _ = std::fs::remove_file(&dst);
        to_bmp(src, &dst);
        assert_eq!(&std::fs::read(&dst).unwrap()[..2], b"BM");
        let _ = std::fs::remove_file(dst);
    }
    #[test]
    fn ends_explorer_on_markers_or_after_grace() {
        let s = Duration::from_secs;
        assert!(may_end_explorer(true, Duration::ZERO, false, 0));
        assert!(!may_end_explorer(false, s(30), false, 0));
        assert!(may_end_explorer(false, s(90), false, 3));
        assert!(!may_end_explorer(false, s(9), true, 0));
        assert!(may_end_explorer(false, s(15), true, 0));
        assert!(!may_end_explorer(false, s(20), true, 1));
        assert!(may_end_explorer(false, s(30), true, 1));
    }
    #[test]
    fn watches_the_autostart_exes() {
        let list = [r#""C:\a b\Steam.exe" -silent"#.to_string(), r"C:\d\y.exe /background".to_string(), r#""C:\Users\u\Startup\x.lnk""#.to_string()];
        let (exes, untracked) = super::expected_autostart(&list);
        assert_eq!((exes.clone(), untracked), (vec!["steam.exe".to_string(), "y.exe".to_string()], 1));
        let running = [(1, "STEAM.EXE".to_string()), (2, "explorer.exe".to_string())];
        assert_eq!(super::missing_autostart(&exes, &running), ["y.exe"]);
        assert!(super::missing_autostart(&exes, &[(1, "steam.exe".into()), (3, "y.exe".into())]).is_empty());
        let sq = [r#"C:\Users\u\AppData\Local\Discord\Update.exe --processStart Discord.exe"#.to_string(), r#""C:\S\Update.exe" --processStart "slack.exe" --process-start-args "--startup""#.to_string()];
        assert_eq!(super::expected_autostart(&sq).0, ["discord.exe", "slack.exe"]);
    }
    #[test]
    fn finds_the_exe_in_run_commands() {
        assert_eq!(exe_path(r#""C:\a b\x.exe" --hidden"#).as_deref(), Some(r"C:\a b\x.exe"));
        assert_eq!(exe_path(r"C:\d\y.exe /background").as_deref(), Some(r"C:\d\y.exe"));
        assert_eq!(exe_path("script.bat"), None);
        assert!(exe_path(r"%windir%\system32\z.exe").unwrap().to_lowercase().ends_with(r"system32\z.exe"));
    }
    #[test]
    fn parses_reg_query_lines() {
        let out = "\nHKEY_CURRENT_USER\\X\n    Foo    REG_SZ    foo.exe --x\n    Bar    REG_EXPAND_SZ    %APPDATA%\\bar.exe\n    Empty    REG_SZ    \n";
        assert_eq!(parse_run(out), ["foo.exe --x", "%APPDATA%\\bar.exe"]);
        assert_eq!(super::parse_run_named("    Steam Client    REG_SZ    \"C:\\s\\steam.exe\" -silent\n"), [("Steam Client".to_string(), "\"C:\\s\\steam.exe\" -silent".to_string())]);
    }
    #[test]
    fn reads_task_managers_disabled_entries() {
        let out = "\nHKEY_CURRENT_USER\\...\\StartupApproved\\Run\n    Discord    REG_BINARY    030000006A1B2C3D4E5F6071\n    OneDrive    REG_BINARY    020000000000000000000000\n    Spotify Web    REG_BINARY    07000000FFFFFFFF00000000\n    Odd    REG_BINARY    06\n    Junk    REG_BINARY    \n";
        let off = super::parse_disabled(out);
        assert!(off.contains("discord") && off.contains("spotify web"));
        assert!(!off.contains("onedrive") && !off.contains("odd") && !off.contains("junk"));
    }
    #[test]
    fn splits_autostart_commands() {
        assert_eq!(
            super::split_autostart_cmd(r#""C:\Program Files\App\app.exe" --minimized -x"#),
            Some((r"C:\Program Files\App\app.exe".to_string(), "--minimized -x".to_string()))
        );
        assert_eq!(
            super::split_autostart_cmd(r"C:\Tools\tray.exe /silent"),
            Some((r"C:\Tools\tray.exe".to_string(), "/silent".to_string()))
        );
        assert_eq!(super::split_autostart_cmd(r#""C:\Users\u\Startup\foo.lnk""#), None);
        assert!(super::split_autostart_cmd(r"%windir%\system32\z.exe --ok").unwrap().0.to_lowercase().ends_with(r"\z.exe"));
    }
}
