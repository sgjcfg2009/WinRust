use crate::*;

pub(crate) fn bar_dir() -> PathBuf {
    program_files().join("topbar")
}

pub(crate) const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

pub(crate) fn cfg_path() -> PathBuf {
    bar_dir().join("topbar.cfg")
}

pub(crate) fn od_hidden() -> bool {
    fs::read_to_string(cfg_path()).map_or(true, |c| !c.contains("hide_onedrive=0"))
}

pub(crate) fn set_od_hidden(v: bool) -> Result<(), String> {
    fs::create_dir_all(bar_dir()).and_then(|_| fs::write(cfg_path(), format!("hide_onedrive={}\n", v as u8))).map_err(|e| e.to_string())
}

pub(crate) fn ps_strip() -> String {
    format!(r"{} $t=[string]$(if(Test-Path $p){{Get-Content $p -Raw}}); $t=[regex]::Replace($t,'(?s)# >>> topbar >>>.*?# <<< topbar <<<\r?\n?','');", profile_path())
}
pub(crate) const PS_BLOCK: &str = include_str!("profile.ps1");
pub(crate) const SHELLS: [&str; 2] = ["powershell", "pwsh"];

pub(crate) fn profile_install() -> Result<(), String> {
    shells_run(&format!("{}$b=@'\n{PS_BLOCK}'@; New-Item -Force -ItemType Directory (Split-Path $p) | Out-Null; Set-Content $p ($t.TrimEnd() + [Environment]::NewLine + $b) -Encoding utf8", ps_strip()))
}

pub(crate) fn profile_uninstall() -> Result<(), String> {
    shells_run(&format!("{} if($t.Trim()){{Set-Content $p $t -Encoding utf8}}elseif(Test-Path $p){{Remove-Item $p}}", ps_strip()))
}

pub(crate) fn shells_run(script: &str) -> Result<(), String> {
    let r = run(SHELLS[0], &["-NoProfile", "-Command", script]);
    let _ = run(SHELLS[1], &["-NoProfile", "-Command", script]);
    r
}

pub(crate) fn bar_install() -> Result<(), String> {
    override_windhawk();
    override_startallback();
    let dst = bar_dir().join("topbar.exe");
    let rsh = bar_dir().join("reshell.exe");
    kill_procs(&["topbar.exe", "reshell.exe"]);
    write_payload("topbar.exe", &dst)?;
    write_payload("reshell.exe", &rsh)?;
    if logon_task("reshell", &rsh) {
        winrust_common::reg::delete_value(RUN_KEY, Some("reshell"));
    } else if !winrust_common::reg::set_str(RUN_KEY, Some("reshell"), &format!("\"{}\"", rsh.display())) {
        return Err(format!("{RUN_KEY}: failed to register reshell"));
    }
    let _ = winrust_common::launch::program(&rsh.to_string_lossy());
    run(dst.to_str().unwrap(), &["--restore"])?;
    if register_logon_task("topbar", &dst, "", true).is_ok() && run("schtasks", &["/run", "/tn", "topbar"]).is_ok() {
        winrust_common::reg::delete_value(RUN_KEY, Some("topbar"));
    } else {
        WARN.lock().unwrap_or_else(|e| e.into_inner()).push("topbar task was not created: it starts via Run, without administrator rights".into());
        if !winrust_common::reg::set_str(RUN_KEY, Some("topbar"), &format!("\"{}\"", dst.display())) {
            return Err(format!("{RUN_KEY}: failed to register topbar"));
        }
        let _ = winrust_common::launch::program(&dst.to_string_lossy());
    }
    if rx_dir().join("rs-shell.exe").is_file() && winrust_common::reg::get_dword(RX_SWITCH, "ReplaceExplorer") == Some(1) {
        match enable_direct_shell() {
            Ok(true) => {}
            Ok(false) => {}
            Err(e) => soft("direct shell", Err(e)),
        }
    }
    soft("PowerShell profile was not written", profile_install());
    Ok(())
}

pub(crate) fn bar_uninstall() -> Result<(), String> {
    restore_direct_shell();
    winrust_common::reg::delete_value(RUN_KEY, Some("topbar"));
    winrust_common::reg::delete_value(RUN_KEY, Some("reshell"));
    stop_and_delete_task("topbar");
    stop_and_delete_task("reshell");
    kill_procs(&["reshell.exe"]);
    kill_procs(&["topbar.exe"]);
    restore_windows_taskbar();
    if rx_dir().join("rs-shell.exe").is_file() && winrust_common::reg::get_dword(RX_SWITCH, "ReplaceExplorer") == Some(1) {
        let sh = rx_dir().join("rs-shell.exe");
        if register_logon_task("rs-overlay", &sh, "--overlay", true).is_err() {
            let _ = winrust_common::reg::set_str(RUN_KEY, Some("rs-overlay"), &format!("\"{}\" --overlay", sh.display()));
        }
        if winrust_common::proc::shell_explorers().is_empty() {
            let _ = winrust_common::proc::start_shell_explorer();
        }
    }
    if !rx_dir().join("rust-explorer.exe").is_file() {
        restore_startallback();
    }
    soft("PowerShell profile", profile_uninstall());
    rm_dir_checked(&bar_dir())?;
    if let Some(ad) = appdata() {
        for f in [
            "topbar-usage.txt",
            "topbar-tray.txt",
            "topbar-start.txt",
            "topbar-pins.txt",
            "topbar-pin-order.txt",
            "topbar-explorer-pin.txt",
            "topbar-taskbar-state.txt",
        ] {
            rm_file(&ad.join(f));
        }
        rm_dir(&ad.join("topbar-taskband"));
    }
    Ok(())
}
