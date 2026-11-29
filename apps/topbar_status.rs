use super::*;

pub(crate) const WM_STATUS_DONE: u32 = WM_APP + 21;

enum StatusCmd {
    Poll { wifi: bool },
    SetVol(i32),
    AddVol(i32),
    ToggleMute,
    ResetAudio,
}

unsafe fn query_endpoint_volume(ep: &mut Option<IAudioEndpointVolume>) -> Option<(i32, bool)> {
    if ep.is_none() {
        *ep = (|| -> windows::core::Result<IAudioEndpointVolume> {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            en.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
        })()
        .ok();
    }
    let v = ep.as_ref().and_then(|e| Some(((e.GetMasterVolumeLevelScalar().ok()? * 100.0).round() as i32, e.GetMute().ok()?.as_bool())));
    if v.is_none() {
        *ep = None;
    }
    v
}

unsafe fn query_wifi_and_inet(wlan: &mut HANDLE) -> (i32, bool) {
    let mut q = -1;
    if wlan.is_null() {
        let mut ver = 0u32;
        if WlanOpenHandle(2, null(), &mut ver, wlan) != 0 {
            *wlan = null_mut();
        }
    }
    if !wlan.is_null() {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
        if WlanEnumInterfaces(*wlan, null(), &mut list) != 0 {
            WlanCloseHandle(*wlan, null());
            *wlan = null_mut();
        } else {
            let l = &*list;
            for i in 0..l.dwNumberOfItems as usize {
                let ifc = &*l.InterfaceInfo.as_ptr().add(i);
                let (mut size, mut data) = (0u32, null_mut());
                if ifc.isState == wlan_interface_state_connected && WlanQueryInterface(*wlan, &ifc.InterfaceGuid, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) == 0 {
                    q = (*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes.wlanSignalQuality as i32;
                    WlanFreeMemory(data);
                }
            }
            WlanFreeMemory(list as *const _);
        }
    }
    use windows_sys::Win32::{NetworkManagement::IpHelper::GetNetworkConnectivityHint, Networking::WinSock::{NL_NETWORK_CONNECTIVITY_HINT, NetworkConnectivityLevelHintConstrainedInternetAccess, NetworkConnectivityLevelHintInternetAccess}};
    let mut hint: NL_NETWORK_CONNECTIVITY_HINT = zeroed();
    let inet = GetNetworkConnectivityHint(&mut hint) != 0 || {
        let lvl = hint.ConnectivityLevel;
        lvl == NetworkConnectivityLevelHintInternetAccess || lvl == NetworkConnectivityLevelHintConstrainedInternetAccess
    };
    (q, inet)
}

fn status_worker() -> &'static std::sync::mpsc::Sender<StatusCmd> {
    static TX: std::sync::OnceLock<std::sync::mpsc::Sender<StatusCmd>> = std::sync::OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<StatusCmd>();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let mut ep: Option<IAudioEndpointVolume> = None;
            let mut wlan: HANDLE = null_mut();
            let mut last_wifi = (-2i32, false);
            while let Ok(cmd) = rx.recv() {
                let mut need_wifi = matches!(cmd, StatusCmd::Poll { wifi: true });
                let apply_cmd = |c: StatusCmd, ep: &mut Option<IAudioEndpointVolume>| {
                    match c {
                        StatusCmd::SetVol(v) => {
                            if ep.is_none() {
                                let _ = query_endpoint_volume(ep);
                            }
                            if let Some(e) = ep.as_ref() {
                                let _ = e.SetMasterVolumeLevelScalar(v.clamp(0, 100) as f32 / 100.0, null());
                                let _ = e.SetMute(false, null());
                            }
                            query_endpoint_volume(ep)
                        }
                        StatusCmd::AddVol(delta) => {
                            let cur = query_endpoint_volume(ep).map_or(0, |x| x.0.max(0));
                            let v = (cur + delta).clamp(0, 100);
                            if let Some(e) = ep.as_ref() {
                                let _ = e.SetMasterVolumeLevelScalar(v as f32 / 100.0, null());
                                let _ = e.SetMute(false, null());
                            }
                            query_endpoint_volume(ep)
                        }
                        StatusCmd::ToggleMute => {
                            if let Some((_v, m)) = query_endpoint_volume(ep) {
                                if let Some(e) = ep.as_ref() {
                                    let _ = e.SetMute(!m, null());
                                }
                            }
                            query_endpoint_volume(ep)
                        }
                        StatusCmd::ResetAudio => {
                            *ep = None;
                            query_endpoint_volume(ep)
                        }
                        StatusCmd::Poll { .. } => query_endpoint_volume(ep),
                    }
                };
                let mut vol_res = apply_cmd(cmd, &mut ep);
                while let Ok(next) = rx.try_recv() {
                    if matches!(next, StatusCmd::Poll { wifi: true }) {
                        need_wifi = true;
                    }
                    vol_res = apply_cmd(next, &mut ep);
                }
                if need_wifi || last_wifi.0 == -2 {
                    last_wifi = query_wifi_and_inet(&mut wlan);
                }
                let (v, muted) = vol_res.unwrap_or((-1, false));
                let wp = ((v as i16 as u16) as usize) | ((muted as usize) << 16);
                let lp = ((last_wifi.0 as i16 as u16) as isize) | ((last_wifi.1 as isize) << 16);
                let bar = BAR.load(Relaxed) as HWND;
                if !bar.is_null() {
                    PostMessageW(bar, WM_STATUS_DONE, wp, lp);
                }
            }
            if !wlan.is_null() {
                WlanCloseHandle(wlan, null());
            }
            windows::Win32::System::Com::CoUninitialize();
        });
        tx
    })
}

pub(crate) unsafe fn read_volume() {
    let _ = status_worker().send(StatusCmd::Poll { wifi: false });
}

pub(crate) unsafe fn reset_audio() {
    let _ = status_worker().send(StatusCmd::ResetAudio);
}

pub(crate) unsafe fn request_status(wifi: bool) {
    let _ = status_worker().send(StatusCmd::Poll { wifi });
}

pub(crate) unsafe fn set_volume(v: i32) {
    let clamped = v.clamp(0, 100);
    VOL.set((clamped, false));
    let _ = status_worker().send(StatusCmd::SetVol(clamped));
}

pub(crate) unsafe fn add_volume(delta: i32) {
    let cur = VOL.get();
    if cur.0 >= 0 {
        VOL.set(((cur.0 + delta).clamp(0, 100), false));
    }
    let _ = status_worker().send(StatusCmd::AddVol(delta));
}

pub(crate) unsafe fn toggle_mute() {
    let cur = VOL.get();
    VOL.set((cur.0, !cur.1));
    let _ = status_worker().send(StatusCmd::ToggleMute);
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Link {
    Wifi(i32),
    NoInternet(i32),
    Cable,
    Offline,
}

pub(crate) fn net() -> Link {
    match (WIFI.get(), INET.get()) {
        (q, true) if q >= 0 => Link::Wifi(q),
        (q, false) if q >= 0 => Link::NoInternet(q),
        (_, true) => Link::Cable,
        _ => Link::Offline,
    }
}

pub(crate) fn arcs_lit(q: i32) -> i32 {
    if q >= 67 { 3 } else if q >= 34 { 2 } else { 1 }
}

thread_local! {
    static GLYPH_FONTS: RefCell<Vec<(i32, HFONT)>> = const { RefCell::new(Vec::new()) };
}

pub(crate) unsafe fn reset_glyph_fonts() {
    GLYPH_FONTS.with_borrow_mut(|cache| {
        for (_, f) in cache.drain(..) {
            if !f.is_null() {
                DeleteObject(f);
            }
        }
    });
}

unsafe fn glyph_font(px: i32) -> HFONT {
    let px = px.max(8);
    GLYPH_FONTS.with_borrow_mut(|cache| {
        if let Some(&(_, f)) = cache.iter().find(|&&(s, _)| s == px) {
            return f;
        }
        winrust_common::ui::ensure_fluent_icons();
        let f = CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, wide(winrust_common::style::icon_face()).as_ptr());
        cache.push((px, f));
        f
    })
}

unsafe fn draw_fluent_glyph(dc: HDC, cx: i32, cy: i32, px: i32, glyph: &str, c: u32) {
    let prev = SelectObject(dc, glyph_font(px));
    let half = (px + sc(8)) / 2;
    crate::text(dc, glyph, RECT { left: cx - half, top: cy - half, right: cx + half, bottom: cy + half }, c, DT_CENTER);
    SelectObject(dc, prev);
}

pub(crate) unsafe fn wifi_glyph(dc: HDC, cx: i32, cy: i32, s: i32, lit: i32, on: u32, _off: u32, mark: u8) {
    let (glyph, col) = match mark {
        1 => ("\u{EB55}", on),
        2 => ("\u{EB55}", WARN),
        _ => (
            match lit {
                3.. => "\u{E701}",
                2 => "\u{EC3E}",
                1 => "\u{EC3D}",
                _ => "\u{EC3C}",
            },
            on,
        ),
    };
    draw_fluent_glyph(dc, cx, cy, s, glyph, col);
}

pub(crate) unsafe fn chevron(dc: HDC, cx: i32, cy: i32, s: i32, deg: f32, c: u32) {
    let norm = ((deg % 360.0) + 360.0) % 360.0;
    let glyph = if (45.0..135.0).contains(&norm) {
        "\u{E76C}"
    } else if (135.0..225.0).contains(&norm) {
        "\u{E70D}"
    } else if (225.0..315.0).contains(&norm) {
        "\u{E76B}"
    } else {
        "\u{E70E}"
    };
    draw_fluent_glyph(dc, cx, cy, (s * 2).max(sc(10)), glyph, c);
}

pub(crate) unsafe fn cable_glyph(dc: HDC, cx: i32, cy: i32, s: i32, c: u32) {
    draw_fluent_glyph(dc, cx, cy, s, "\u{E839}", c);
}

pub(crate) unsafe fn volume_glyph(dc: HDC, cx: i32, cy: i32, s: i32, vol: i32, muted: bool, c: u32) {
    let glyph = if muted {
        "\u{E74F}"
    } else if vol <= 0 {
        "\u{E992}"
    } else if vol < 34 {
        "\u{E993}"
    } else if vol < 67 {
        "\u{E994}"
    } else {
        "\u{E995}"
    };
    draw_fluent_glyph(dc, cx, cy, s, glyph, c);
}

pub(crate) unsafe fn net_icon(dc: HDC, cx: i32, cy: i32, s: i32) {
    let (on, off) = (pal().text, mix(pal().dim, pal().bg, 0.45));
    match net() {
        Link::Wifi(q) => wifi_glyph(dc, cx, cy, s, arcs_lit(q), on, off, 0),
        Link::NoInternet(q) => wifi_glyph(dc, cx, cy, s, arcs_lit(q), mix(on, pal().bg, 0.3), off, 2),
        Link::Offline => wifi_glyph(dc, cx, cy, s, 0, on, mix(pal().dim, pal().bg, 0.2), 1),
        Link::Cable => cable_glyph(dc, cx, cy, s, on),
    }
}
