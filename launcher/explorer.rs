use crate::*;
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, RRF_RT_REG_DWORD,
    RegCloseKey, RegFlushKey, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

#[path = "dword_snapshot.rs"]
mod dword_snapshot;
use dword_snapshot::{Dword, backup_and_set, restore};

pub(crate) fn rx_dir() -> PathBuf {
    program_files().join("rust-explorer")
}

pub(crate) const RX_STATE: &str = r"HKLM\SOFTWARE\plugin-launcher\rust-explorer";
pub(crate) const WINLOGON_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
pub(crate) const USER_WINLOGON: &str = r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
pub(crate) const INI_BOOT_SHELL: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\IniFileMapping\system.ini\boot";
pub(crate) const INI_USR_SHELL: &str = r"USR:Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
pub(crate) const INI_SYS_SHELL: &str = r"SYS:Microsoft\Windows NT\CurrentVersion\Winlogon";
pub(crate) const RX_SWITCH: &str = r"HKCU\Software\rs-shell";
pub(crate) const RX_FOLDERS: [(usize, &str); 4] = [
    (0, r"HKCU\Software\Classes\Directory\shell\open"),
    (1, r"HKCU\Software\Classes\Directory\shell\explore"),
    (4, r"HKCU\Software\Classes\Drive\shell\open"),
    (5, r"HKCU\Software\Classes\Drive\shell\explore"),
];
const RX_LEGACY_FOLDERS: [(usize, &str); 2] = [
    (2, r"HKCU\Software\Classes\Folder\shell\open"),
    (3, r"HKCU\Software\Classes\Folder\shell\explore"),
];

const RX_SVCS: [(&str, u32); 5] = [("PcaSvc", 4), ("InventorySvc", 4), ("lfsvc", 4), ("cbdhsvc", 4), ("DoSvc", 3)];
const SPLIT_KEY: &str = r"HKLM\SYSTEM\CurrentControlSet\Control";
const SPLIT_VALUE: &str = "SvcHostSplitThresholdInKB";

fn trim_settings() -> impl Iterator<Item = (&'static str, String, &'static str, u32)> {
    RX_SVCS.into_iter()
        .map(|(service, start)| (service, svc_key(service), "Start", start))
        .chain(std::iter::once((SPLIT_VALUE, SPLIT_KEY.into(), SPLIT_VALUE, 0x4000000)))
}

fn trim_subkey(key: &str) -> Vec<u16> {
    wide(key.strip_prefix(r"HKLM\").expect("service settings live under HKLM"))
}

fn trim_registry_error(key: &str, name: &str, code: u32) -> String {
    format!(r"{key}\{name}: {}", std::io::Error::from_raw_os_error(code as i32))
}

fn trim_read((key, name): Dword<'_>) -> Result<Option<u32>, String> {
    let subkey = trim_subkey(key);
    let mut value = 0u32;
    let mut len = size_of::<u32>() as u32;
    let code = with_wide(name, |value_name| unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), value_name, RRF_RT_REG_DWORD,
            null_mut(), (&mut value as *mut u32).cast(), &mut len)
    });
    match code {
        ERROR_SUCCESS if len == size_of::<u32>() as u32 => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => Err(trim_registry_error(key, name, ERROR_INVALID_DATA)),
        _ => Err(trim_registry_error(key, name, code)),
    }
}

fn trim_write((key, name): Dword<'_>, value: u32) -> Result<(), String> {
    let subkey = trim_subkey(key);
    let mut handle = null_mut();
    let code = unsafe {
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut handle)
    };
    if code != ERROR_SUCCESS {
        return Err(trim_registry_error(key, name, code));
    }
    let bytes = value.to_le_bytes();
    let mut code = with_wide(name, |value_name| unsafe {
        RegSetValueExW(handle, value_name, 0, REG_DWORD, bytes.as_ptr(), bytes.len() as u32)
    });
    if code == ERROR_SUCCESS && key == RX_STATE {
        code = unsafe { RegFlushKey(handle) };
    }
    unsafe { RegCloseKey(handle) };
    if code != ERROR_SUCCESS {
        return Err(trim_registry_error(key, name, code));
    }
    if trim_read((key, name))? != Some(value) {
        return Err(format!("{key}: could not verify the write to {name}"));
    }
    Ok(())
}

const NO_LONGER_TRIMMED: [&str; 2] = ["cbdhsvc", "PcaSvc"];

fn apply_service_trim() {
    for (backup, key, value, new) in trim_settings().filter(|s| !NO_LONGER_TRIMMED.contains(&s.0)) {
        let result = backup_and_set((&key, value), (RX_STATE, backup), new, trim_read, trim_write);
        if matches!(&result, Ok(true)) && value == "Start" && new == 4 {
            let _ = run("sc.exe", &["stop", backup]);
        }
        soft(backup, result.map(|_| ()));
    }
}

fn restore_service_trim() -> Result<(), String> {
    let mut restored = false;
    for (backup, key, value, _) in trim_settings() {
        match restore((&key, value), (RX_STATE, backup), trim_read, trim_write) {
            Ok(saved) => restored |= saved,
            Err(e) => soft(backup, Err(e)),
        }
    }
    if !restored && rx_dir().join("rust-explorer.exe").is_file() {
        WARN.lock().unwrap_or_else(|e| e.into_inner()).push("no service settings were backed up; the current values were left in place".into());
    }
    Ok(())
}

pub(crate) fn rx_folders_bak(i: usize) -> PathBuf {
    rx_dir().join(format!("folders-{i}.reg"))
}

pub(crate) fn rx_lnk() -> PathBuf {
    program_data().join(r"plugin-launcher\rs-overlay.lnk")
}

pub(crate) fn enable_direct_shell() -> Result<bool, String> {
    let sh = rx_dir().join("rs-shell.exe");
    let bar = bar_dir().join("topbar.exe");
    if !sh.is_file() || !bar.is_file() || winrust_common::reg::get_dword(RX_SWITCH, "ReplaceExplorer") != Some(1) {
        return Ok(false);
    }
    if winrust_common::reg::get_str(RX_STATE, "PrevIniShell").is_none() {
        let prev_ini = winrust_common::reg::get_str(INI_BOOT_SHELL, "Shell").unwrap_or_else(|| INI_SYS_SHELL.to_string());
        if !winrust_common::reg::set_str(RX_STATE, Some("PrevIniShell"), &prev_ini) {
            return Err(format!("{RX_STATE}: failed to save PrevIniShell"));
        }
    }
    if winrust_common::reg::get_dword(RX_STATE, "PrevUserShellSaved").is_none() {
        match winrust_common::reg::get_str(USER_WINLOGON, "Shell") {
            Some(prev) if !winrust_common::contains_ascii_ci(&prev, "rs-shell") => {
                if !winrust_common::reg::set_str(RX_STATE, Some("PrevUserShell"), &prev)
                    || !winrust_common::reg::set_dword(RX_STATE, "PrevUserShellSaved", 1)
                {
                    return Err(format!("{RX_STATE}: failed to save PrevUserShell"));
                }
            }
            _ => {
                if !winrust_common::reg::set_dword(RX_STATE, "PrevUserShellSaved", 2) {
                    return Err(format!("{RX_STATE}: failed to mark PrevUserShellSaved"));
                }
            }
        }
    }
    if !winrust_common::reg::set_str(INI_BOOT_SHELL, Some("Shell"), INI_USR_SHELL) {
        return Err(format!("{INI_BOOT_SHELL}: failed to enable per-user Winlogon Shell mapping"));
    }
    let shell_cmd = format!("\"{}\"", sh.display());
    if !winrust_common::reg::set_str(USER_WINLOGON, Some("Shell"), &shell_cmd) {
        return Err(format!("{USER_WINLOGON}: failed to set rs-shell as Winlogon Shell"));
    }
    winrust_common::reg::delete_value(RUN_KEY, Some("rs-overlay"));
    stop_and_delete_task("rs-overlay");
    let rsh = bar_dir().join("reshell.exe");
    if register_ondemand_task("topbar", &bar, "", true).is_ok() {
        winrust_common::reg::delete_value(RUN_KEY, Some("topbar"));
    }
    if rsh.is_file() && register_ondemand_task("reshell", &rsh, "", true).is_ok() {
        winrust_common::reg::delete_value(RUN_KEY, Some("reshell"));
    }
    Ok(true)
}

pub(crate) fn restore_direct_shell() {
    let saved_kind = winrust_common::reg::get_dword(RX_STATE, "PrevUserShellSaved");
    let cur_user = winrust_common::reg::get_str(USER_WINLOGON, "Shell");
    if saved_kind.is_some() || cur_user.as_deref().is_some_and(|s| winrust_common::contains_ascii_ci(s, "rs-shell")) {
        match saved_kind {
            Some(1) => {
                if let Some(prev) = winrust_common::reg::get_str(RX_STATE, "PrevUserShell") {
                    if !winrust_common::reg::set_str(USER_WINLOGON, Some("Shell"), &prev) {
                        soft("User Winlogon Shell", Err(format!("{USER_WINLOGON}: failed to restore Shell")));
                    }
                }
            }
            _ => {
                winrust_common::reg::delete_value(USER_WINLOGON, Some("Shell"));
            }
        }
    }
    let prev_ini = winrust_common::reg::get_str(RX_STATE, "PrevIniShell");
    let cur_ini = winrust_common::reg::get_str(INI_BOOT_SHELL, "Shell");
    if prev_ini.is_some() || cur_ini.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(INI_USR_SHELL)) {
        let target = prev_ini.as_deref().unwrap_or(INI_SYS_SHELL);
        if !winrust_common::reg::set_str(INI_BOOT_SHELL, Some("Shell"), target) {
            soft("IniFileMapping Shell", Err(format!("{INI_BOOT_SHELL}: failed to restore Shell")));
        }
    }
    winrust_common::reg::delete_value(RX_STATE, Some("PrevIniShell"));
    winrust_common::reg::delete_value(RX_STATE, Some("PrevUserShell"));
    winrust_common::reg::delete_value(RX_STATE, Some("PrevUserShellSaved"));
}

fn save_windows_desktop_icons() {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory},
            Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx},
            Threading::{OpenProcess, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE},
        },
        UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowThreadProcessId, SendMessageW},
    };
    let Ok(appdata) = env::var("APPDATA") else { return };
    let dst = PathBuf::from(appdata).join(r"rust-explorer\desktop-icons.txt");
    if dst.is_file() {
        return;
    }
    unsafe {
        let pm = with_wide("Progman", |c| with_wide("Program Manager", |t| FindWindowW(c, t)));
        let mut dv = if !pm.is_null() { with_wide("SHELLDLL_DefView", |c| FindWindowExW(pm, null_mut(), c, null())) } else { null_mut() };
        if dv.is_null() {
            let mut ww = null_mut();
            with_wide("WorkerW", |wc| {
                with_wide("SHELLDLL_DefView", |dc| {
                    loop {
                        ww = FindWindowExW(null_mut(), ww, wc, null());
                        if ww.is_null() { break; }
                        dv = FindWindowExW(ww, null_mut(), dc, null());
                        if !dv.is_null() { break; }
                    }
                });
            });
        }
        if dv.is_null() { return; }
        let lv = with_wide("SysListView32", |c| FindWindowExW(dv, null_mut(), c, null()));
        if lv.is_null() { return; }
        let n = SendMessageW(lv, 0x1004 , 0, 0) as i32;
        if n <= 0 { return; }
        let mut pid = 0u32;
        GetWindowThreadProcessId(lv, &mut pid);
        let proc = OpenProcess(PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE, 0, pid);
        if proc.is_null() { return; }
        let mem = VirtualAllocEx(proc, null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if !mem.is_null() {
            use std::fmt::Write;
            let mut out = String::new();
            let mut pt = [0i32; 2];
            let mut lvi = [0u8; 88];
            let mut txt = [0u16; 260];
            let mut rw = 0usize;
            for i in 0..n {
                SendMessageW(lv, 0x1010 , i as usize, mem as isize);
                ReadProcessMemory(proc, mem, pt.as_mut_ptr().cast(), 8, &mut rw);
                lvi.fill(0);
                lvi[0..4].copy_from_slice(&1u32.to_le_bytes());
                lvi[4..8].copy_from_slice(&(i as u32).to_le_bytes());
                lvi[24..32].copy_from_slice(&((mem as usize + 128) as u64).to_le_bytes());
                lvi[32..36].copy_from_slice(&250u32.to_le_bytes());
                WriteProcessMemory(proc, mem, lvi.as_ptr().cast(), lvi.len(), &mut rw);
                let ch = (SendMessageW(lv, 0x1073 , i as usize, mem as isize) as usize).min(250);
                if ch > 0 && ReadProcessMemory(proc, (mem as usize + 128) as *const _, txt.as_mut_ptr().cast(), ch * 2, &mut rw) != 0 {
                    let name = String::from_utf16_lossy(&txt[..ch]);
                    if !name.is_empty() {
                        let _ = writeln!(out, "{}\t{}\t{name}", pt[0], pt[1]);
                    }
                }
            }
            if !out.is_empty() {
                if let Some(p) = dst.parent() { let _ = fs::create_dir_all(p); }
                let _ = fs::write(&dst, out);
            }
            VirtualFreeEx(proc, mem, 0, MEM_RELEASE);
        }
        CloseHandle(proc);
    }
}

pub(crate) fn rx_install() -> Result<(), String> {
    override_windhawk();
    override_startallback();
    save_windows_desktop_icons();
    let fresh = !rx_dir().join("rust-explorer.exe").is_file()
        && trim_read((RX_STATE, "AutoRestartShell"))?.is_none();
    kill_procs(&["rs-shell.exe", "rust-explorer.exe"]);
    let (fm, sh) = (rx_dir().join("rust-explorer.exe"), rx_dir().join("rs-shell.exe"));
    write_payload("rust-explorer.exe", &fm)?;
    write_payload("rs-shell.exe", &sh)?;
    if winrust_common::reg::get_dword(RX_STATE, "AutoRestartShell").is_none() {
        let v = winrust_common::reg::get_dword(WINLOGON_KEY, "AutoRestartShell").unwrap_or(1);
        if !winrust_common::reg::set_dword(RX_STATE, "AutoRestartShell", v) {
            return Err(format!("{RX_STATE}: failed to save AutoRestartShell"));
        }
    }
    for (i, _) in RX_LEGACY_FOLDERS {
        let bak = rx_folders_bak(i);
        if bak.is_file() {
            let _ = run("reg", &["import", &bak.display().to_string()]);
            let _ = fs::remove_file(&bak);
        }
    }
    winrust_common::reg::heal_folder_verb_override();
    for (i, k) in RX_FOLDERS {
        let bak = rx_folders_bak(i);
        let cmd_key = format!(r"{k}\command");
        let ours = winrust_common::reg::get_str_opt(&cmd_key, None)
            .is_some_and(|c| winrust_common::contains_ascii_ci(&c, "rust-explorer"));
        if !bak.is_file() && !ours && winrust_common::reg::exists(k, None) {
            run("reg", &["export", k, &bak.display().to_string(), "/y"])?;
        }
    }
    let open_cmd = format!("\"{}\" \"%1\"", fm.display());
    for (_, k) in RX_FOLDERS {
        let c = format!(r"{k}\command");
        if !winrust_common::reg::set_str(&c, None, &open_cmd)
            || !winrust_common::reg::set_str(&c, Some("DelegateExecute"), "")
        {
            return Err(format!("{c}: failed to register rust-explorer verb"));
        }
    }
    if !winrust_common::reg::set_dword(RX_SWITCH, "ReplaceExplorer", 1) {
        return Err(format!("{RX_SWITCH}: failed to set ReplaceExplorer"));
    }
    let direct_ok = enable_direct_shell().unwrap_or_else(|e| {
        soft("direct shell", Err(e));
        false
    });
    let mut overlay_task_ok = false;
    if !direct_ok {
        overlay_task_ok = register_logon_task("rs-overlay", &sh, "--overlay", true).is_ok();
        if overlay_task_ok {
            winrust_common::reg::delete_value(RUN_KEY, Some("rs-overlay"));
        } else {
            WARN.lock().unwrap_or_else(|e| e.into_inner()).push("rs-overlay task was not created: it starts via Run, with a Windows startup delay".into());
            if !winrust_common::reg::set_str(RUN_KEY, Some("rs-overlay"), &format!("\"{}\" --overlay", sh.display())) {
                return Err(format!("{RUN_KEY}: failed to register rs-overlay"));
            }
        }
    }
    if !winrust_common::reg::set_dword(WINLOGON_KEY, "AutoRestartShell", 0) {
        return Err(format!("{WINLOGON_KEY}: failed to clear AutoRestartShell"));
    }
    if fresh {
        apply_service_trim();
    }
    soft("Start menu shortcut 'Rust Explorer' was not created", shortcut(&start_lnk("Rust Explorer"), &fm, ""));
    let _ = run("ie4uinit.exe", &["-show"]);
    let lnk = rx_lnk();
    let _ = fs::create_dir_all(lnk.parent().unwrap());
    soft("overlay is not running now: it starts at the next logon", shortcut(&lnk, &sh, "--overlay"));
    if direct_ok {
        let _ = Command::new(&sh).arg("--overlay").creation_flags(0x0800_0000).spawn();
    } else if !(overlay_task_ok && run("schtasks", &["/run", "/tn", "rs-overlay"]).is_ok()) {
        let _ = Command::new("explorer.exe").arg(&lnk).spawn();
    }
    Ok(())
}

pub(crate) fn rx_uninstall() -> Result<(), String> {
    restore_direct_shell();
    winrust_common::reg::delete_value(RUN_KEY, Some("rs-overlay"));
    stop_and_delete_task("rs-overlay");
    winrust_common::reg::delete_tree(RX_SWITCH);
    kill_procs(&["rs-shell.exe"]);
    kill_procs(&["rust-explorer.exe"]);
    let bar = bar_dir().join("topbar.exe");
    if bar.is_file() {
        let rsh = bar_dir().join("reshell.exe");
        if register_logon_task("topbar", &bar, "", true).is_err() {
            let _ = winrust_common::reg::set_str(RUN_KEY, Some("topbar"), &format!("\"{}\"", bar.display()));
        }
        if rsh.is_file() && !logon_task("reshell", &rsh) {
            let _ = winrust_common::reg::set_str(RUN_KEY, Some("reshell"), &format!("\"{}\"", rsh.display()));
        }
    }
    soft("service trim", restore_service_trim());
    let back = winrust_common::reg::get_dword(RX_STATE, "AutoRestartShell").unwrap_or(1);
    if winrust_common::reg::get_dword(WINLOGON_KEY, "AutoRestartShell") != Some(back) {
        if !winrust_common::reg::set_dword(WINLOGON_KEY, "AutoRestartShell", back) {
            soft("AutoRestartShell", Err(format!("{WINLOGON_KEY}: failed to restore AutoRestartShell")));
        }
    }
    for (i, k) in RX_FOLDERS.into_iter().chain(RX_LEGACY_FOLDERS) {
        winrust_common::reg::delete_tree(k);
        let bak = rx_folders_bak(i);
        if bak.is_file() {
            soft(&format!("folder verbs {k} were not restored"), run("reg", &["import", &bak.display().to_string()]));
        }
    }
    winrust_common::reg::heal_folder_verb_override();
    if winrust_common::proc::shell_explorers().is_empty() {
        if !winrust_common::launch::program(r"C:\Windows\explorer.exe") {
            let _ = winrust_common::proc::start_shell_explorer();
        }
    }
    if !bar_dir().join("topbar.exe").is_file() {
        restore_startallback();
    }
    rm_file(&rx_lnk());
    rm_file(&start_lnk("Rust Explorer"));
    rm_dir_checked(&rx_dir())?;
    if let Some(ad) = appdata() {
        rm_dir(&ad.join("rust-explorer"));
        for f in ["desktop-icons-hidden.txt", "small-icons", "icon-size"] {
            rm_file(&ad.join("WinRust").join(f));
        }
    }
    if let Some(lad) = local_appdata() {
        rm_dir(&lad.join("rs-shell"));
        rm_dir(&lad.join("rust-explorer"));
    }
    winrust_common::reg::delete_tree(RX_STATE);
    Ok(())
}
