use super::*;

thread_local! {
    static SET_HWND: Cell<HWND> = const { Cell::new(null_mut()) };
    static SET_OPENING: Cell<bool> = const { Cell::new(false) };
    static SET_T0: Cell<u64> = const { Cell::new(0) };
    static SET_HOT: Cell<i32> = const { Cell::new(-1) };
    static SET_DRAG: Cell<Option<i32>> = const { Cell::new(None) };
    static SET_RESET: Cell<bool> = const { Cell::new(false) };
    static SET_LBUF: RefCell<LayeredBuf> = const { RefCell::new(LayeredBuf::new()) };
    static SET_FONTS: Cell<(u32, [HFONT; 4])> = const { Cell::new((0, [null_mut(); 4])) };
}

const SW: i32 = 544;
const SH: i32 = 296;

pub(crate) unsafe fn style_menu() {
    let cur = SET_HWND.get();
    if !cur.is_null() && IsWindow(cur) != 0 {
        DestroyWindow(cur);
        SET_HWND.set(null_mut());
        return;
    }
    SET_HOT.set(-1);
    SET_RESET.set(false);
    let hi = GetModuleHandleW(null());
    static CLS: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    let cls = CLS.get_or_init(|| wide("topbar_settings_panel"));
    static REG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !REG.swap(true, Relaxed) {
        let wc = WNDCLASSW { lpfnWndProc: Some(set_proc), hInstance: hi, hCursor: LoadCursorW(null_mut(), IDC_ARROW), lpszClassName: cls.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
    }
    let s = winrust_common::ui::fit_scale(SW, SH, SCALE.get(), sc(16), sc(64));
    let (w, h) = ((SW as f32 * s).round() as i32, (SH as f32 * s).round() as i32);
    let wa = winrust_common::ui::work_area();
    let x = ((wa.right + wa.left - w) / 2).max(wa.left + sc(8));
    let y = if at_top() { bar_h() + sc(12) } else { (bar_top() - sc(12) - h).max(wa.top + sc(8)) };
    let hw = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED, cls.as_ptr(), null(), WS_POPUP, x, y, w, h, null_mut(), null_mut(), hi, null());
    SET_HWND.set(hw);
    SET_T0.set(now_ms());
    SET_OPENING.set(true);
    set_paint(hw);
    SetWindowPos(hw, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
    force_fg(hw);
    SET_OPENING.set(false);
}

fn sscale(cw: i32, ch: i32) -> f32 {
    if cw <= 0 || ch <= 0 {
        winrust_common::ui::fit_scale(SW, SH, SCALE.get(), sc(16), sc(64))
    } else {
        (cw as f32 / SW as f32).min(ch as f32 / SH as f32).max(0.5)
    }
}

fn sr(l: i32, t: i32, r_: i32, b: i32, s: f32) -> RECT {
    RECT { left: (l as f32 * s).round() as i32, top: (t as f32 * s).round() as i32, right: (r_ as f32 * s).round() as i32, bottom: (b as f32 * s).round() as i32 }
}

const POS_IDS: i32 = 10;
const BSTYLE_IDS: i32 = 15;
const BSIZE_IDS: i32 = 20;
const BOP_SLIDER: i32 = 30;
const SSIZE_IDS: i32 = 40;
const SOP_SLIDER: i32 = 50;
const BEH_IDS: i32 = 60;
const BGLASS_IDS: i32 = 70;
const ACT_COLORS: i32 = 90;
const ACT_RESET: i32 = 91;

fn for_each_set_item(s: f32, mut f: impl FnMut(RECT, i32, &'static str, bool, bool)) {
    use i18n::style::{self as st, Side};
    f(sr(SW - 160, 10, SW - 88, 34, s), ACT_COLORS, "Colors…", false, false);
    let armed = SET_RESET.get();
    f(sr(SW - 82, 10, SW - 14, 34, s), ACT_RESET, if armed { "Confirm?" } else { "Reset" }, armed, true);

    let bar_styles = ["Classic", "Float"];
    let cur_bstyle = st::bar_style();
    for (k, &lbl) in bar_styles.iter().enumerate() {
        let x = 108 + k as i32 * 96;
        f(sr(x, 54, x + 90, 80, s), BSTYLE_IDS + k as i32, lbl, cur_bstyle == k as u8, false);
    }

    let glass_lbls = ["Default", "Blur", "Acrylic", "Clear", "Liquid"];
    let cur_glass = st::bar_glass();
    for (k, &lbl) in glass_lbls.iter().enumerate() {
        let x = 108 + k as i32 * 85;
        f(sr(x, 94, x + 80, 120, s), BGLASS_IDS + k as i32, lbl, cur_glass == k as u8, false);
    }

    let pos_lbls = ["Bottom", "Left", "Right"];
    let sides = [Side::Bottom, Side::Left, Side::Right];
    let cur_side = st::side();
    for (k, &lbl) in pos_lbls.iter().enumerate() {
        let x = 108 + k as i32 * 64;
        f(sr(x, 134, x + 60, 160, s), POS_IDS + k as i32, lbl, cur_side == sides[k], false);
    }
    let sz_lbls = ["S", "M", "L"];
    let cur_bsz = st::bar_size();
    for (k, &lbl) in sz_lbls.iter().enumerate() {
        let x = 382 + k as i32 * 50;
        f(sr(x, 134, x + 46, 160, s), BSIZE_IDS + k as i32, lbl, cur_bsz == k as u8, false);
    }

    f(sr(108, 174, SW - 64, 200, s), BOP_SLIDER, "", false, false);

    let cur_ssz = st::start_size();
    for (k, &lbl) in sz_lbls.iter().enumerate() {
        let x = 108 + k as i32 * 44;
        f(sr(x, 214, x + 40, 240, s), SSIZE_IDS + k as i32, lbl, cur_ssz == k as u8, false);
    }
    f(sr(304, 214, SW - 64, 240, s), SOP_SLIDER, "", false, false);

    let behs = [
        ("Auto-hide", st::autohide()),
        ("Align left", st::align_left()),
        ("Start left", st::start_left()),
        ("Alt+Tab mon", st::alttab_per_monitor()),
    ];
    for (k, (lbl, on)) in behs.iter().enumerate() {
        let x = 108 + k as i32 * 107;
        f(sr(x, 254, x + 102, 280, s), BEH_IDS + k as i32, lbl, *on, false);
    }
}

fn set_hit(s: f32, x: i32, y: i32) -> Option<i32> {
    let mut hit = None;
    for_each_set_item(s, |r, id, _, _, _| {
        if hit.is_none() && x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            hit = Some(id);
        }
    });
    hit
}

unsafe fn set_paint(hw: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(hw, &mut cr);
    if cr.right <= 0 || cr.bottom <= 0 {
        EndPaint(hw, &ps);
        return;
    }
    let s = sscale(cr.right, cr.bottom);
    let (dc, _, _) = SET_LBUF.with_borrow_mut(|b| b.begin(wdc, cr.right, cr.bottom));
    let border_col = if style().light() { mix(pal().bg, pal().line, 0.9) } else { mix(pal().bg, pal().text, 0.14) };
    let rad_w = rr(16);
    fill(dc, cr, pal().bg, rad_w);
    stroke_round(dc, cr, border_col, 255, rad_w, 1.0);
    SetBkMode(dc, TRANSPARENT as i32);

    let s_bits = s.to_bits();
    let [f_title, f_lbl, f_btn, f_glyph] = {
        let (cb, mut fa) = SET_FONTS.get();
        if cb != s_bits || fa[0].is_null() {
            for f in fa {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
            let (face, gface) = (wide(ui_face()), wide(winrust_common::style::icon_face()));
            let mk = |f: &[u16], px: i32, wt: i32| CreateFontW(-((px as f32 * s).round() as i32), 0, 0, 0, wt, 0, 0, 0, 1, 0, 0, 5, 0, f.as_ptr());
            fa = [mk(&face, 14, 600), mk(&face, 12, 400), mk(&face, 12, 600), mk(&gface, 15, 400)];
            SET_FONTS.set((s_bits, fa));
        }
        fa
    };
    let of = SelectObject(dc, f_glyph);
    text(dc, "\u{E713}", sr(14, 10, 36, 34, s), pal().accent, DT_CENTER);
    SelectObject(dc, f_title);
    text(dc, "Bar settings", sr(42, 10, SW - 170, 34, s), pal().text, DT_LEFT);
    fill(dc, sr(0, 44, SW, 45, s), mix(pal().bg, pal().text, 0.08), 0);

    SelectObject(dc, f_lbl);
    let labels = [
        (sr(14, 54, 104, 80, s), "Style"),
        (sr(14, 94, 104, 120, s), "Glass"),
        (sr(14, 134, 104, 160, s), "Position"),
        (sr(318, 134, 378, 160, s), "Size"),
        (sr(14, 174, 104, 200, s), "Bar opacity"),
        (sr(14, 214, 104, 240, s), "Start menu"),
        (sr(248, 214, 300, 240, s), "Opacity"),
        (sr(14, 254, 104, 280, s), "Behavior"),
    ];
    for (rc, lbl) in labels {
        text(dc, lbl, rc, pal().dim, DT_LEFT);
    }

    let hot = SET_HOT.get();
    let rad = (4.0 * s).round() as i32;
    let card = i18n::style::card();
    let card_border = mix(card, pal().text, 0.12);
    for_each_set_item(s, |rc, id, lbl, active, danger| {
        if id == BOP_SLIDER || id == SOP_SLIDER {
            let (val, min_v) = if id == BOP_SLIDER { (i18n::style::bar_opacity(), 0) } else { (i18n::style::start_opacity(), 15) };
            let t = ((val as i32 - min_v) as f32 / (100 - min_v) as f32).clamp(0.0, 1.0);
            let pad = (8.0 * s).round() as i32;
            let tx0 = rc.left + pad;
            let tx1 = (rc.right - pad).max(tx0 + 1);
            let ty = (rc.top + rc.bottom) / 2;
            let th = (3.0 * s).round().max(2.0) as i32;
            let kx = tx0 + ((tx1 - tx0) as f32 * t).round() as i32;
            let kr = (6.5 * s).round().max(4.0) as i32;
            fill(dc, RECT { left: tx0, top: ty - th / 2, right: tx1, bottom: ty + th - th / 2 }, mix(card, pal().text, 0.16), th);
            fill(dc, RECT { left: tx0, top: ty - th / 2, right: kx.max(tx0 + 1), bottom: ty + th - th / 2 }, pal().accent, th);
            fill(dc, RECT { left: kx - kr, top: ty - kr, right: kx + kr, bottom: ty + kr }, pal().accent, kr * 2);
            SelectObject(dc, f_lbl);
            text(dc, &format!("{val}%"), RECT { left: rc.right + (6.0 * s).round() as i32, top: rc.top, right: sr(SW - 14, 0, SW, 0, s).left, bottom: rc.bottom }, pal().text, DT_RIGHT);
            return;
        }
        let is_hot = hot == id;
        let bg = if active {
            if danger { BAD } else { pal().accent }
        } else if is_hot {
            mix(card, pal().text, 0.08)
        } else {
            card
        };
        fill(dc, rc, bg, rad);
        if !active {
            stroke_round(dc, rc, card_border, 255, rad, 1.0);
        }
        let fg = if active {
            if danger { rgb(255, 255, 255) } else { i18n::style::on_accent() }
        } else if danger {
            BAD
        } else {
            pal().text
        };
        SelectObject(dc, if active { f_btn } else { f_lbl });
        text(dc, lbl, rc, fg, DT_CENTER);
    });

    SelectObject(dc, of);
    EndPaint(hw, &ps);
    LayeredBuf::present(hw, cr.right, cr.bottom, dc);
}

unsafe fn apply_slider(hw: HWND, s: f32, id: i32, x: i32) {
    let r = if id == BOP_SLIDER { sr(108, 174, SW - 64, 200, s) } else { sr(304, 214, SW - 64, 240, s) };
    let pad = (8.0 * s).round() as i32;
    let tx0 = r.left + pad;
    let tx1 = (r.right - pad).max(tx0 + 1);
    let t = ((x - tx0) as f32 / (tx1 - tx0) as f32).clamp(0.0, 1.0);
    if id == BOP_SLIDER {
        i18n::style::set_bar_opacity((t * 100.0).round() as u8);
    } else {
        i18n::style::set_start_opacity((15.0 + t * 85.0).round() as u8);
    }
    relook(false);
    InvalidateRect(hw, null(), 0);
}

unsafe extern "system" fn set_proc(hw: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use i18n::style::{self as st, Side};
    match msg {
        WM_PAINT => set_paint(hw),
        WM_ERASEBKGND => return 1,
        WM_ACTIVATE if wp & 0xffff == 0 => {
            if SET_OPENING.get() || now_ms().saturating_sub(SET_T0.get()) < 250 {
                return 0;
            }
            SET_HWND.set(null_mut());
            DestroyWindow(hw);
        }
        WM_KEYDOWN if wp == VK_ESCAPE as usize => {
            SET_HWND.set(null_mut());
            DestroyWindow(hw);
        }
        WM_MOUSEMOVE => {
            let mut cr: RECT = zeroed();
            GetClientRect(hw, &mut cr);
            let s = sscale(cr.right, cr.bottom);
            let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16 & 0xffff) as i16 as i32);
            if let Some(id) = SET_DRAG.get() {
                apply_slider(hw, s, id, x);
                return 0;
            }
            let h = set_hit(s, x, y).unwrap_or(-1);
            if SET_HOT.replace(h) != h {
                InvalidateRect(hw, null(), 0);
            }
        }
        WM_LBUTTONUP => {
            if SET_DRAG.take().is_some() {
                windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
        }
        WM_LBUTTONDOWN => {
            let mut cr: RECT = zeroed();
            GetClientRect(hw, &mut cr);
            let s = sscale(cr.right, cr.bottom);
            let (x, y) = ((lp & 0xffff) as i16 as i32, (lp >> 16 & 0xffff) as i16 as i32);
            if let Some(id) = set_hit(s, x, y) {
                if id == BOP_SLIDER || id == SOP_SLIDER {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(hw);
                    SET_DRAG.set(Some(id));
                    SET_RESET.set(false);
                    apply_slider(hw, s, id, x);
                    return 0;
                }
                let mut moved = false;
                match id {
                    x if (BSTYLE_IDS..BSTYLE_IDS + 2).contains(&x) => {
                        st::set_bar_style((x - BSTYLE_IDS) as u8);
                        moved = true;
                    }
                    x if (BGLASS_IDS..BGLASS_IDS + 5).contains(&x) => {
                        st::set_bar_glass((x - BGLASS_IDS) as u8);
                        PostMessageW(HWND_BROADCAST, st::msg(), 0, 0);
                    }
                    x if (POS_IDS..POS_IDS + 3).contains(&x) => {
                        st::set_side([Side::Bottom, Side::Left, Side::Right][(x - POS_IDS) as usize]);
                        moved = true;
                    }
                    x if (BSIZE_IDS..BSIZE_IDS + 3).contains(&x) => {
                        st::set_bar_size((x - BSIZE_IDS) as u8);
                        moved = true;
                    }
                    x if (SSIZE_IDS..SSIZE_IDS + 3).contains(&x) => {
                        st::set_start_size((x - SSIZE_IDS) as u8);
                    }
                    x if x == BEH_IDS => {
                        st::set_autohide(!st::autohide());
                        moved = true;
                    }
                    x if x == BEH_IDS + 1 => {
                        st::set_align_left(!st::align_left());
                    }
                    x if x == BEH_IDS + 2 => {
                        st::set_start_left(!st::start_left());
                    }
                    x if x == BEH_IDS + 3 => {
                        st::set_alttab_per_monitor(!st::alttab_per_monitor());
                    }
                    ACT_COLORS => {
                        SET_HWND.set(null_mut());
                        DestroyWindow(hw);
                        colors_page();
                        return 0;
                    }
                    ACT_RESET => {
                        if SET_RESET.get() {
                            st::reset_all();
                            SET_RESET.set(false);
                            moved = true;
                        } else {
                            SET_RESET.set(true);
                            InvalidateRect(hw, null(), 0);
                            return 0;
                        }
                    }
                    _ => {}
                }
                if id != ACT_RESET {
                    SET_RESET.set(false);
                }
                relook(moved);
                InvalidateRect(hw, null(), 0);
            }
        }
        _ => return DefWindowProcW(hw, msg, wp, lp),
    }
    0
}

pub(crate) unsafe fn gear_page(glyph: &'static str, title: &str, sub: &str, items: Vec<fly::MItem>, pick: impl FnOnce(usize) + 'static) {
    let bar = BAR.load(Relaxed) as HWND;
    fly::menu(tip_cx(&bar_layout(bar), GEAR), Some((null_mut(), glyph, title.to_string(), sub.to_string())), items, pick);
}

pub(crate) fn back() -> fly::MItem {
    fly::MItem::new("‹   Back")
}

pub(crate) unsafe fn relook(moved: bool) {
    let bar = BAR.load(Relaxed) as HWND;
    place(bar);
    if moved {
        bar_step(bar);
    }
    apply_opacity(bar);
    InvalidateRect(bar, null(), 0);
}

pub(crate) unsafe fn set_bar_composition(hwnd: HWND, state: u32, gradient_color: u32) {
    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: i32,
    }
    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut std::ffi::c_void,
        cb_data: usize,
    }
    type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;
    static FN: std::sync::OnceLock<Option<SetWcaFn>> = std::sync::OnceLock::new();
    let f = *FN.get_or_init(|| {
        let u32_mod = GetModuleHandleW(wide("user32.dll").as_ptr());
        if u32_mod.is_null() {
            return None;
        }
        let p = windows_sys::Win32::System::LibraryLoader::GetProcAddress(u32_mod, b"SetWindowCompositionAttribute\0".as_ptr());
        p.map(|addr| std::mem::transmute::<_, SetWcaFn>(addr))
    });
    if let Some(set_wca) = f {
        let mut pol = AccentPolicy {
            accent_state: state,
            accent_flags: if state == 4 { 2 } else { 0 },
            gradient_color,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19,
            pv_data: &mut pol as *mut AccentPolicy as *mut std::ffi::c_void,
            cb_data: size_of::<AccentPolicy>(),
        };
        set_wca(hwnd, &mut data);
    }
}

pub(crate) unsafe fn sync_bar_rgn(hwnd: HWND) {
    thread_local! {
        static LAST_RGN: Cell<(i32, i32, i32)> = const { Cell::new((0, 0, -1)) };
    }
    let glass = i18n::style::bar_glass();
    let use_rgn = matches!(glass, 1 | 2 | 4) && (dock() || float_bar());
    let mut cr: RECT = zeroed();
    GetClientRect(hwnd, &mut cr);
    let rad = if !use_rgn {
        0
    } else if dock() {
        cr.bottom
    } else {
        sc(14) * 2
    };
    let key = (cr.right, cr.bottom, if use_rgn { rad } else { -1 });
    if LAST_RGN.get() == key {
        return;
    }
    LAST_RGN.set(key);
    if use_rgn && cr.right > 0 && cr.bottom > 0 {
        let rgn = windows_sys::Win32::Graphics::Gdi::CreateRoundRectRgn(0, 0, cr.right + 1, cr.bottom + 1, rad, rad);
        windows_sys::Win32::Graphics::Gdi::SetWindowRgn(hwnd, rgn, 1);
    } else {
        windows_sys::Win32::Graphics::Gdi::SetWindowRgn(hwnd, null_mut(), 1);
    }
}

pub(crate) unsafe fn extend_dwm_frame(hwnd: HWND, enable: bool) {
    let m = if enable {
        windows_sys::Win32::UI::Controls::MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 }
    } else {
        windows_sys::Win32::UI::Controls::MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 0, cyBottomHeight: 0 }
    };
    let _ = windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea(hwnd, &m);
    let no_border: u32 = 0xFFFF_FFFE;
    let _ = windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
        hwnd,
        34,
        &no_border as *const _ as *const std::ffi::c_void,
        size_of::<u32>() as u32,
    );
}

pub(crate) unsafe fn apply_opacity(hwnd: HWND) {
    thread_local! {
        static LAST_MODE: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
    }
    let op = i18n::style::bar_opacity();
    let glass = i18n::style::bar_glass();
    let use_dwm = matches!(glass, 1 | 2 | 4);
    let want_layered = !use_dwm;
    let want_ulw = want_layered && (op < 100 || dock() || float_bar() || glass == 3);
    if LAST_MODE.get() != Some((want_layered, want_ulw)) {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if want_layered {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | (WS_EX_LAYERED as isize));
        } else {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
        }
        SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
    }
    LAST_MODE.set(Some((want_layered, want_ulw)));
    if want_layered && !want_ulw {
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
    }
    extend_dwm_frame(hwnd, use_dwm);
    match glass {
        1 => set_bar_composition(hwnd, 3, 0),
        2 => {
            let a = if op == 100 { 136u32 } else { ((op as u32 * 190) / 100).max(24) };
            set_bar_composition(hwnd, 4, (a << 24) | (pal().bg & 0x00FF_FFFF));
        }
        4 => {
            let tint = if style().light() { 0x00F5_F7FA } else { 0x0009_0909 };
            let a = if op == 100 { if style().light() { 40u32 } else { 20u32 } } else { ((op as u32 * 28) / 100).max(10) };
            set_bar_composition(hwnd, 4, (a << 24) | tint);
        }
        _ => set_bar_composition(hwnd, 0, 0),
    }
    sync_bar_rgn(hwnd);
}

pub(crate) unsafe fn colors_page() {
    use windows_sys::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
    const PCT: [u8; 7] = [100, 85, 70, 50, 30, 15, 0];
    let colors = [
        "Background",
        "Lines and borders",
        "Hover",
        "Pressed and selected",
        "Accent",
        "Text",
        "Secondary text",
    ];
    let cur = i18n::style::custom_colors().unwrap_or([u32::MAX; 7]);
    let p = i18n::style::pal();
    let now = [p.bg, p.line, p.hover, p.active, p.accent, p.text, p.dim];
    let mut items = vec![back(), fly::MItem::head("Colors (dot on the right: changed by you)").sep()];
    items.extend(colors.iter().enumerate().map(|(i, n)| fly::MItem::new(*n).swatch(now[i]).on(cur[i] != u32::MAX)));
    items.push(fly::MItem::head("Bar opacity"));
    items.extend(PCT.iter().map(|&v| fly::MItem::new(match v {
        100 => "100 %, solid".to_string(),
        0 => "0 %, completely transparent".to_string(),
        _ => format!("{v} %"),
    }).on(i18n::style::bar_opacity() == v)));
    items.push(fly::MItem::new("Back to the theme's colors").danger().sep());
    let (c0, o0) = (2, 3 + colors.len());
    gear_page("\u{E790}", "Colors and transparency", "On top of the chosen theme", items, move |i| {
        let bar = BAR.load(Relaxed) as HWND;
        if i == 0 {
            return style_menu();
        } else if (c0..c0 + colors.len()).contains(&i) {
            static CUST: std::sync::Mutex<[u32; 16]> = std::sync::Mutex::new([0xFFFFFF; 16]);
            let mut cust = CUST.lock().unwrap_or_else(|e| e.into_inner());
            let mut cc: CHOOSECOLORW = zeroed();
            cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
            cc.hwndOwner = bar;
            cc.rgbResult = now[i - c0];
            cc.lpCustColors = cust.as_mut_ptr();
            cc.Flags = CC_RGBINIT | CC_FULLOPEN;
            if ChooseColorW(&mut cc) != 0 {
                i18n::style::set_custom_color(i - c0, Some(cc.rgbResult));
            }
        } else if let Some(&v) = i.checked_sub(o0).and_then(|k| PCT.get(k)) {
            i18n::style::set_bar_opacity(v);
        } else {
            i18n::style::reset_custom();
        }
        apply_opacity(bar);
        InvalidateRect(bar, null(), 0);
        colors_page();
    });
}
