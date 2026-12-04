
#![allow(unsafe_op_in_unsafe_fn)]
use super::*;
use std::{cell::Cell, collections::HashMap, path::Path};
use windows_sys::Win32::{
    Graphics::{
        Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute},
        Gdi::*,
        GdiPlus::{
            CombineModeReplace, FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateBitmapFromScan0,
            GdipCreateFromHDC, GdipCreatePath, GdipCreatePen1,
            GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDisposeImage, GdipDrawImageRectI,
            GdipDrawPath, GdipFillPath, GdipFillRectangle, GdipGetImageGraphicsContext, GdipResetClip, GdipResetPath,
            GdipSetClipPath, GdipSetInterpolationMode, GdipSetPixelOffsetMode,
            GdipSetSmoothingMode, GpBitmap, GpBrush, GpGraphics, GpImage, GpPath, GpPen,
            InterpolationModeHighQualityBicubic, PixelOffsetModeHalf, SmoothingModeAntiAlias,
            UnitPixel,
        },
    },
    System::SystemInformation::GetTickCount64,
    UI::{
        Controls::{ImageList_GetIcon, MARGINS},
        Input::KeyboardAndMouse::{GetFocus, GetKeyState, ReleaseCapture, SetCapture, TRACKMOUSEEVENT, TME_LEAVE, TrackMouseEvent},
    },
};

pub use winrust_common::style::{effective_ex_glass as ex_glass, ex_glass as ex_glass_raw, pal, rgb, ui_face};
pub fn listbg() -> u32 { if winrust_common::style::style().light() { winrust_common::style::card() } else { mix(pal().bg, pal().text, 0.025) } }
pub fn toolbar_bg() -> u32 { if winrust_common::style::style().light() { mix(pal().bg, 0x00FF_FFFF, 0.55) } else { mix(pal().bg, pal().text, 0.055) } }
pub fn cmd_bg() -> u32 { if winrust_common::style::style().light() { pal().bg } else { mix(pal().bg, pal().text, 0.03) } }
pub fn pill() -> u32 { if winrust_common::style::style().light() { mix(pal().bg, pal().text, 0.06) } else { mix(pal().bg, pal().text, 0.09) } }
pub fn off() -> u32 { mix(pal().dim, pal().bg, 0.45) }

pub const CHROME_H: i32 = 92;
pub const STATUS_H: i32 = 34;
pub const WM_UI: u32 = WM_APP + 4;
const WM_MOUSELEAVE: u32 = 0x02A3;

const NONE: i32 = -1;
const BACK: i32 = 1;
const FWD: i32 = 2;
const UP: i32 = 3;
const RELOAD: i32 = 4;
const SEARCH: i32 = 5;
const VIEW: i32 = 6;
const PLUS: i32 = 7;
const NEW_BTN: i32 = 8;
const SORT_BTN: i32 = 9;
const CMD: i32 = 10;
const MORE_BTN: i32 = 15;
const WIN_MIN: i32 = 16;
const WIN_MAX: i32 = 17;
const WIN_CLOSE: i32 = 18;
const GLASS_BTN: i32 = 19;
const CMD_GLYPHS: [&str; 5] = ["\u{E8C6}", "\u{E8C8}", "\u{E77F}", "\u{E8AC}", "\u{E74D}"];
const TAB: i32 = 100;
const CLOSE: i32 = 200;
const CRUMB: i32 = 400;

thread_local! {
    static CRUMBS: RefCell<Vec<(RECT, PathBuf)>> = const { RefCell::new(Vec::new()) };
    static SEARCHING: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn set_search(q: Option<String>) { SEARCHING.set(q); }

pub fn crumb_path(i: usize) -> Option<PathBuf> { CRUMBS.with_borrow(|c| c.get(i).map(|x| x.1.clone())) }

fn crumb_at(x: i32, y: i32) -> Option<usize> { CRUMBS.with_borrow(|c| c.iter().position(|(r, _)| inside(r, x, y))) }

fn crumbs_of(dir: &Path) -> Vec<(String, PathBuf)> {
    if dir == Path::new(crate::THIS_PC_KEY) {
        return vec![("This PC".into(), dir.to_path_buf())];
    }
    let mut acc = PathBuf::new();
    dir.components().filter_map(|c| {
        acc.push(c.as_os_str());
        match c {
            std::path::Component::RootDir => None,
            std::path::Component::Prefix(p) => { acc.push("\\"); Some((p.as_os_str().to_string_lossy().into_owned(), acc.clone())) }
            _ => Some((c.as_os_str().to_string_lossy().into_owned(), acc.clone())),
        }
    }).collect()
}

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static HV: RefCell<HashMap<i32, (f32, u64)>> = RefCell::new(HashMap::new());
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static HOT: Cell<i32> = const { Cell::new(NONE) };
    static PRESS: Cell<(i32, u64)> = const { Cell::new((i32::MIN, 0)) };
    static BRUSH: Cell<isize> = const { Cell::new(0) };
}

pub fn init_scale() {
    unsafe {
        let dc = GetDC(ptr::null_mut());
        SCALE.set(GetDeviceCaps(dc, LOGPIXELSX as i32) as f32 / 96.0);
        ReleaseDC(ptr::null_mut(), dc);
    }
}

pub fn scale() -> f32 { SCALE.get() }

pub fn sc(v: i32) -> i32 { (v as f32 * SCALE.get()).round() as i32 }

fn now() -> u64 { unsafe { GetTickCount64() } }

fn ease(t: f32) -> f32 { t * t * (3.0 - 2.0 * t) }

pub(crate) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        (x + (y - x) * t) as u32
    };
    ch(0) | ch(8) << 8 | ch(16) << 16
}

fn hv(key: i32, on: bool) -> f32 {
    let t = now();
    let target = if on { 1.0 } else { 0.0 };
    let v = HV.with_borrow_mut(|m| {
        let e = m.entry(key).or_insert((0.0, t));
        let dt = t.saturating_sub(e.1).min(50) as f32;
        e.1 = t;
        e.0 = if e.0 < target { (e.0 + dt / 120.0).min(target) } else { (e.0 - dt / 200.0).max(target) };
        e.0
    });
    if v != target { BUSY.set(true); }
    ease(v)
}

fn press_t(key: i32) -> f32 {
    let (k, t0) = PRESS.get();
    let t = now().saturating_sub(t0) as f32 / 320.0;
    if k != key || t >= 1.0 { return 0.0; }
    BUSY.set(true);
    (1.0 - t) * (1.0 - t)
}

pub fn font(px: i32, weight: i32, face: &str) -> isize {
    unsafe { CreateFontW(-sc(px), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, w(face).as_ptr()) as isize }
}

unsafe fn set_wca_accent(hwnd: HWND, state: u32, gradient_color: u32) {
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
        pv_data: *mut core::ffi::c_void,
        cb_data: usize,
    }
    type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;
    static FN: std::sync::OnceLock<Option<SetWcaFn>> = std::sync::OnceLock::new();
    let f = *FN.get_or_init(|| {
        let u32_mod = GetModuleHandleW(w("user32.dll").as_ptr());
        if u32_mod.is_null() { return None; }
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
            pv_data: &mut pol as *mut AccentPolicy as *mut core::ffi::c_void,
            cb_data: size_of::<AccentPolicy>(),
        };
        set_wca(hwnd, &mut data);
    }
}

pub unsafe fn apply_explorer_glass(h: HWND) {
    if h.is_null() || crate::desk() { return; }
    let g = ex_glass();
    let m = if g == 0 {
        MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 0, cyBottomHeight: 0 }
    } else {
        MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 }
    };
    let _ = DwmExtendFrameIntoClientArea(h, &m);
    let no_border: u32 = 0xFFFF_FFFE;
    let _ = DwmSetWindowAttribute(h, 34, &no_border as *const _ as *const _, size_of::<u32>() as u32);
    let dark: i32 = if winrust_common::style::style().light() { 0 } else { 1 };
    let _ = DwmSetWindowAttribute(h, 20, &dark as *const _ as *const _, size_of::<i32>() as u32);
    let backdrop: u32 = match g {
        1 => 2,
        2 | 4 => 3,
        _ => 1,
    };
    let hr = DwmSetWindowAttribute(h, 38, &backdrop as *const _ as *const _, size_of::<u32>() as u32);
    if hr != 0 && matches!(g, 1 | 2 | 4) {
        set_wca_accent(h, 3, 0);
    } else if hr == 0 {
        set_wca_accent(h, 0, 0);
    }
    let blk = GetStockObject(BLACK_BRUSH as i32) as usize;
    let old = SetClassLongPtrW(
        h,
        GCLP_HBRBACKGROUND,
        if g == 0 { CreateSolidBrush(pal().bg) as isize } else { blk as isize },
    );
    if old != 0 && old != blk {
        DeleteObject(old as HGDIOBJ);
    }
}

pub unsafe fn glass_menu(h: HWND) {
    let cur = ex_glass_raw();
    let items = [
        MenuItem::new(1, "Auto (Follow Taskbar)", "\u{E770}").checked(cur == 0),
        MenuItem::new(5, "Liquid Glass", "\u{F4A5}").sep().checked(cur == 4),
        MenuItem::new(3, "Acrylic", "\u{E790}").checked(cur == 2),
        MenuItem::new(2, "Blur", "\u{E727}").checked(cur == 1),
        MenuItem::new(4, "Clear", "\u{E706}").checked(cur == 3),
        MenuItem::new(6, "Solid", "\u{E793}").checked(cur == 5),
    ];
    if let Some(id) = popup_menu(h, &items) {
        winrust_common::style::set_ex_glass((id - 1) as u8);
        restyle(h);
    }
}

pub fn dark_title(h: HWND) {
    unsafe {
        let set = |attr: u32, v: i32| { DwmSetWindowAttribute(h, attr, &v as *const _ as _, 4); };
        set(20, !winrust_common::style::style().light() as i32);
        set(33, if winrust_common::style::style().square() { 1 } else { 2 });
        set(35, pal().bg as i32);
        set(36, pal().text as i32);
        set(34, pal().line as i32);
    }
}

pub fn set_scale_dpi(dpi: u32) {
    if dpi > 0 {
        SCALE.set((dpi as f32 / 96.0).max(0.5));
    }
}

pub unsafe fn on_dpi_changed(h: HWND, wp: WPARAM, lp: LPARAM) {
    set_scale_dpi((wp & 0xFFFF) as u32);
    restyle(h);
    let (edit, list) = ST.with(|c| c.try_borrow().map_or((ptr::null_mut(), ptr::null_mut()), |s| (s.edit, s.list)));
    if !edit.is_null() {
        let old_ef = SendMessageW(edit, WM_GETFONT, 0, 0);
        SendMessageW(edit, WM_SETFONT, font(14, 400, ui_face()) as usize, 1);
        if old_ef != 0 { DeleteObject(old_ef as HGDIOBJ); }
    }
    let r = &*(lp as *const RECT);
    SetWindowPos(h, ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
    if !list.is_null() {
        InvalidateRect(list, ptr::null(), 0);
    }
}

pub unsafe fn restyle(h: HWND) {
    unsafe extern "system" fn each(c: HWND, _: LPARAM) -> i32 {
        let mut cls = [0u16; 32];
        let n = GetClassNameW(c, cls.as_mut_ptr(), 32).max(0) as usize;
        if cls[..n] == [b'S' as u16, b'y' as u16, b's' as u16, b'L' as u16, b'i' as u16, b's' as u16, b't' as u16, b'V' as u16, b'i' as u16, b'e' as u16, b'w' as u16, b'3' as u16, b'2' as u16] {
            style_list(c);
        }
        1
    }
    EnumChildWindows(h, Some(each), 0);
    let (a, b) = FONTS.replace((0, 0));
    for f in [a, b].into_iter().filter(|&f| f != 0) {
        DeleteObject(f as HGDIOBJ);
    }
    for f in CHROME_FONTS.replace([0; 3]).into_iter().filter(|&f| f != 0) { DeleteObject(f as HGDIOBJ); }
    for f in NAV_FONTS.replace([0; 3]).into_iter().filter(|&f| f != 0) { DeleteObject(f as HGDIOBJ); }
    for f in PC_FONTS.replace([0; 4]).into_iter().filter(|&f| f != 0) { DeleteObject(f as HGDIOBJ); }
    for f in MENU_FONTS.replace([0; 2]).into_iter().filter(|&f| f != 0) { DeleteObject(f as HGDIOBJ); }
    for f in HDR_FONTS.replace([0; 2]).into_iter().filter(|&f| f != 0) { DeleteObject(f as HGDIOBJ); }
    for f in [STATUS_FONT.replace(0), LIST_ICO_FONT.replace(0), EMPTY_FONT.replace(0), GRID_ICO_FONT.replace(0), GRID_META_FONT.replace(0), BRUSH.replace(0)].into_iter().filter(|&f| f != 0) {
        DeleteObject(f as HGDIOBJ);
    }
    PC_INFO.with_borrow_mut(|m| m.clear());
    clear_thumb_cache();
    dark_title(h);
    apply_explorer_glass(h);
    RedrawWindow(h, ptr::null(), ptr::null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_FRAME);
}

pub fn style_list(list: HWND) {
    unsafe {
        let light = winrust_common::style::style().light();
        SetWindowTheme(list, w(if light { "Explorer" } else { "DarkMode_Explorer" }).as_ptr(), ptr::null());
        for (m, c) in [(LVM_SETBKCOLOR, listbg()), (LVM_SETTEXTBKCOLOR, listbg()), (LVM_SETTEXTCOLOR, pal().text)] { SendMessageW(list, m, 0, c as isize); }
        let old_f = SendMessageW(list, WM_GETFONT, 0, 0);
        SendMessageW(list, WM_SETFONT, font(14, 400, ui_face()) as usize, 1);
        if old_f != 0 { DeleteObject(old_f as HGDIOBJ); }
        SetWindowSubclass(list, Some(list_sub), 1, 0);
    }
}

pub const ROW_H: i32 = 38;
const HDR_H: i32 = 38;

const fn argb_col(c: u32, a: u8) -> u32 {
    ((a as u32) << 24) | ((c & 255) << 16) | (c & 0xFF00) | ((c >> 16) & 255)
}

unsafe fn create_dib32(dc: HDC, w: i32, h: i32) -> (HBITMAP, *mut core::ffi::c_void) {
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..std::mem::zeroed()
    };
    let mut bits: *mut core::ffi::c_void = ptr::null_mut();
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
    (bmp, bits)
}

unsafe fn init_gp_surface(bits: *mut core::ffi::c_void, w: i32, h: i32) -> (*mut GpBitmap, *mut GpGraphics) {
    let mut gp_bmp: *mut GpBitmap = ptr::null_mut();
    let mut gp_g: *mut GpGraphics = ptr::null_mut();
    if !bits.is_null() && GdipCreateBitmapFromScan0(w, h, w * 4, 0x000E_200B, bits as *const u8, &mut gp_bmp) == 0 && !gp_bmp.is_null() {
        if GdipGetImageGraphicsContext(gp_bmp as *mut GpImage, &mut gp_g) == 0 && !gp_g.is_null() {
            GdipSetSmoothingMode(gp_g, SmoothingModeAntiAlias);
            GdipSetPixelOffsetMode(gp_g, PixelOffsetModeHalf);
            GdipSetInterpolationMode(gp_g, InterpolationModeHighQualityBicubic);
            return (gp_bmp, gp_g);
        }
        GdipDisposeImage(gp_bmp as *mut GpImage);
    }
    (ptr::null_mut(), ptr::null_mut())
}

struct BackBuf {
    dc: HDC,
    bmp: HBITMAP,
    w: i32,
    h: i32,
}

impl BackBuf {
    const fn new() -> Self {
        Self { dc: ptr::null_mut(), bmp: ptr::null_mut(), w: 0, h: 0 }
    }
    unsafe fn get(&mut self, wdc: HDC, w: i32, h: i32) -> HDC {
        let (w, h) = (w.max(1), h.max(1));
        if self.dc.is_null() {
            self.dc = CreateCompatibleDC(wdc);
        }
        if self.bmp.is_null() || self.w != w || self.h != h {
            let nb = CreateCompatibleBitmap(wdc, w, h);
            let prev = SelectObject(self.dc, nb);
            if !self.bmp.is_null() {
                DeleteObject(prev);
            }
            self.bmp = nb;
            self.w = w;
            self.h = h;
        }
        self.dc
    }
}

struct AlphaBuf {
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut core::ffi::c_void,
    gp_bmp: *mut GpBitmap,
    gp_g: *mut GpGraphics,
    w: i32,
    h: i32,
}

impl AlphaBuf {
    const fn new() -> Self {
        Self { dc: ptr::null_mut(), bmp: ptr::null_mut(), bits: ptr::null_mut(), gp_bmp: ptr::null_mut(), gp_g: ptr::null_mut(), w: 0, h: 0 }
    }
    unsafe fn begin(&mut self, wdc: HDC, w: i32, h: i32, clear_px: u32) -> HDC {
        let (w, h) = (w.max(1), h.max(1));
        if self.dc.is_null() {
            self.dc = CreateCompatibleDC(wdc);
        }
        if self.bmp.is_null() || self.w != w || self.h != h {
            if !self.gp_g.is_null() {
                GdipDeleteGraphics(self.gp_g);
                self.gp_g = ptr::null_mut();
            }
            if !self.gp_bmp.is_null() {
                GdipDisposeImage(self.gp_bmp as *mut GpImage);
                self.gp_bmp = ptr::null_mut();
            }
            let (nb, new_bits) = create_dib32(wdc, w, h);
            let prev = SelectObject(self.dc, nb);
            if !self.bmp.is_null() {
                DeleteObject(prev);
            }
            self.bmp = nb;
            self.bits = new_bits;
            self.w = w;
            self.h = h;
            let (gb, gg) = init_gp_surface(self.bits, w, h);
            self.gp_bmp = gb;
            self.gp_g = gg;
        } else if !self.gp_g.is_null() {
            GdipResetClip(self.gp_g);
        }
        if !self.bits.is_null() {
            std::slice::from_raw_parts_mut(self.bits as *mut u32, (w * h) as usize).fill(clear_px);
            EX_BITS.set((self.bits as *mut u32, w, h));
        } else {
            EX_BITS.set((ptr::null_mut(), 0, 0));
        }
        EX_G.set(self.gp_g);
        self.dc
    }
}

unsafe fn finish_alpha_frame() {
    let fg = EX_G.replace(ptr::null_mut());
    if !fg.is_null() {
        GdipResetClip(fg);
    }
    EX_BITS.set((ptr::null_mut(), 0, 0));
    GdiFlush();
}

unsafe fn present_alpha(wdc: HDC, dx: i32, dy: i32, w: i32, h: i32, dc: HDC, _glass: u8) {
    finish_alpha_frame();
    BitBlt(wdc, dx, dy, w, h, dc, 0, 0, SRCCOPY);
}

struct PinnedBmp {
    _px: Box<[u32]>,
    w: i32,
    h: i32,
    gp: isize,
}

impl Drop for PinnedBmp {
    fn drop(&mut self) {
        if self.gp != 0 {
            unsafe { GdipDisposeImage(self.gp as *mut GpImage); }
            self.gp = 0;
        }
    }
}

thread_local! {
    static ROWHOT: Cell<isize> = const { Cell::new(-1) };
    static TRACK_LIST: Cell<bool> = const { Cell::new(false) };
    static TRACK_CHROME: Cell<bool> = const { Cell::new(false) };
    static CHROME_MENU_DOWN: Cell<i32> = const { Cell::new(NONE) };
    static TRACK_NAV: Cell<bool> = const { Cell::new(false) };
    static FONTS: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
    static PC_SEL: Cell<isize> = const { Cell::new(-1) };
    static PC_SCROLL: Cell<i32> = const { Cell::new(0) };
    static PC_COLLAPSED: RefCell<std::collections::HashSet<String>> = RefCell::new(std::collections::HashSet::from(["Folders".to_string()]));
    static CHROME_BUF: RefCell<AlphaBuf> = const { RefCell::new(AlphaBuf::new()) };
    static NAV_BUF: RefCell<AlphaBuf> = const { RefCell::new(AlphaBuf::new()) };
    static PC_BUF: RefCell<AlphaBuf> = const { RefCell::new(AlphaBuf::new()) };
    static DETAILS_BUF: RefCell<AlphaBuf> = const { RefCell::new(AlphaBuf::new()) };
    static STATUS_BUF: RefCell<AlphaBuf> = const { RefCell::new(AlphaBuf::new()) };
    static ICON_BUF: RefCell<BackBuf> = const { RefCell::new(BackBuf::new()) };
    static EX_G: Cell<*mut GpGraphics> = const { Cell::new(ptr::null_mut()) };
    static EX_BITS: Cell<(*mut u32, i32, i32)> = const { Cell::new((ptr::null_mut(), 0, 0)) };
    static THUMB_DATA: RefCell<Vec<PinnedBmp>> = const { RefCell::new(Vec::new()) };
    static HIML_GP_CACHE: RefCell<HashMap<(usize, i32, i32), PinnedBmp>> = RefCell::new(HashMap::new());
    static DETAILS_SEL: RefCell<std::collections::HashSet<usize>> = RefCell::new(std::collections::HashSet::new());
    static DETAILS_FOCUS: Cell<isize> = const { Cell::new(-1) };
    static DETAILS_ANCHOR: Cell<isize> = const { Cell::new(-1) };
    static DETAILS_SCROLL: Cell<i32> = const { Cell::new(0) };
    static DETAILS_HDR_HOT: Cell<i8> = const { Cell::new(-1) };
    static DETAILS_DRAG: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static DETAILS_PENDING_CLICK: Cell<Option<usize>> = const { Cell::new(None) };
    static DETAILS_SBAR: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    static CHROME_FONTS: Cell<[isize; 3]> = const { Cell::new([0; 3]) };
    static NAV_FONTS: Cell<[isize; 3]> = const { Cell::new([0; 3]) };
    static PC_FONTS: Cell<[isize; 4]> = const { Cell::new([0; 4]) };
    static MENU_FONTS: Cell<[isize; 2]> = const { Cell::new([0; 2]) };
    static HDR_FONTS: Cell<[isize; 2]> = const { Cell::new([0; 2]) };
    static STATUS_FONT: Cell<isize> = const { Cell::new(0) };
    static LIST_ICO_FONT: Cell<isize> = const { Cell::new(0) };
    static EMPTY_FONT: Cell<isize> = const { Cell::new(0) };
    static GRID_ICO_FONT: Cell<isize> = const { Cell::new(0) };
    static GRID_META_FONT: Cell<isize> = const { Cell::new(0) };
    static WBUF: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    static IL_XL: Cell<isize> = const { Cell::new(0) };
    static PC_INFO: RefCell<HashMap<String, (String, Option<(u64, u64)>, i32)>> = RefCell::new(HashMap::new());
}



struct RenameDlg {
    bg_brush: HBRUSH,
    bg_col: u32,
    done: bool,
    commit: bool,
}

unsafe extern "system" fn rename_dlg_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let st = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut RenameDlg;
    match m {
        WM_PAINT if !st.is_null() => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(h, &mut cr);
            let st = &*st;
            SetDCBrushColor(dc, st.bg_col);
            FillRect(dc, &cr, GetStockObject(DC_BRUSH as i32) as HBRUSH);
            SetDCBrushColor(dc, pal().line);
            FrameRect(dc, &cr, GetStockObject(DC_BRUSH as i32) as HBRUSH);
            SetDCBrushColor(dc, pal().accent);
            FillRect(dc, &rc(0, cr.bottom - sc(2), cr.right, cr.bottom), GetStockObject(DC_BRUSH as i32) as HBRUSH);
            EndPaint(h, &ps);
            0
        }
        WM_CTLCOLOREDIT if !st.is_null() => {
            let st = &*st;
            let dc = wp as HDC;
            SetTextColor(dc, pal().text);
            SetBkColor(dc, st.bg_col);
            st.bg_brush as isize
        }
        WM_ACTIVATE if !st.is_null() && (wp & 0xFFFF) == 0 => {
            (*st).done = true;
            (*st).commit = false;
            0
        }
        WM_CLOSE if !st.is_null() => {
            (*st).done = true;
            (*st).commit = false;
            0
        }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

pub unsafe fn start_rename(owner: HWND, list: HWND, idx: usize) {
    let info = ST.with(|c| {
        let st = c.try_borrow().ok()?;
        let r = st.rows.get(idx)?;
        if r.hdr || st.dir == Path::new(crate::THIS_PC_KEY) { return None; }
        Some((r.name.clone(), r.dir, st.thumbs))
    });
    let Some((old_name, is_dir, thumbs)) = info else { return };
    if crate::desk() {
        SendMessageW(list, LVM_ENSUREVISIBLE, idx, 0);
    } else if thumbs {
        grid_ensure_visible(list, idx);
    } else {
        details_ensure_visible(list, idx);
    }

    let mut pt = POINT { x: 0, y: 0 };
    let mut box_w = sc(260);
    let mut box_h = sc(28);
    if !thumbs && !crate::desk() {
        let mut cr: RECT = std::mem::zeroed();
        GetClientRect(list, &mut cr);
        let cw0 = col_widths(cr.right)[0];
        let rh = sc(ROW_H);
        let y = sc(HDR_H) + sc(6) + idx as i32 * rh - DETAILS_SCROLL.get();
        let himl = SendMessageW(list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0);
        let (mut iw, mut ih) = (sc(16), sc(16));
        if himl != 0 { ImageList_GetIconSize(himl as _, &mut iw, &mut ih); }
        let tx = sc(26) + iw + sc(12) - sc(6);
        pt = POINT { x: tx, y: y + sc(4) };
        box_w = (cw0 - sc(18) - tx).clamp(sc(120), sc(480));
        box_h = (rh - sc(8)).max(sc(24));
    } else if thumbs && !crate::desk() {
        let mut cr: RECT = std::mem::zeroed();
        GetClientRect(list, &mut cr);
        let r0 = ST.with(|c| c.try_borrow().ok().and_then(|s| grid_layout(cr.right, &s.rows).0.into_iter().find(|&(i, _)| i == idx).map(|(_, r)| r)));
        if let Some(card) = r0 {
            let y = card.bottom - sc(46) - DETAILS_SCROLL.get();
            pt = POINT { x: card.left + sc(6), y };
            box_w = (card.right - card.left - sc(12)).clamp(sc(110), sc(240));
            box_h = sc(28);
        }
    } else {
        let mut ir = RECT { left: LVIR_LABEL as i32, ..std::mem::zeroed() };
        if SendMessageW(list, LVM_GETITEMRECT, idx, &mut ir as *mut _ as isize) != 0 {
            pt = POINT { x: ir.left - sc(4), y: ir.top };
            box_w = (ir.right - ir.left + sc(8)).clamp(sc(160), sc(340));
            box_h = (ir.bottom - ir.top + sc(4)).max(sc(26));
        }
    }
    windows_sys::Win32::Graphics::Gdi::ClientToScreen(list, &mut pt);

    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(mon, &mut mi);
    let wa = mi.rcWork;
    let x = pt.x.clamp(wa.left + sc(6), (wa.right - box_w - sc(6)).max(wa.left));
    let y = pt.y.clamp(wa.top + sc(6), (wa.bottom - box_h - sc(6)).max(wa.top));

    static REG: std::sync::Once = std::sync::Once::new();
    let cls = w("WinRustRenameBox");
    let inst = GetModuleHandleW(ptr::null());
    REG.call_once(|| {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(rename_dlg_proc);
        wc.hInstance = inst;
        wc.lpszClassName = cls.as_ptr();
        wc.hCursor = LoadCursorW(ptr::null_mut(), IDC_IBEAM);
        RegisterClassExW(&wc);
    });

    let bg_col = mix(listbg(), pal().text, 0.06);
    let mut dlg_st = RenameDlg { bg_brush: CreateSolidBrush(bg_col), bg_col, done: false, commit: false };
    let dlg = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        cls.as_ptr(),
        ptr::null(),
        WS_POPUP | WS_VISIBLE,
        x,
        y,
        box_w,
        box_h,
        owner,
        ptr::null_mut(),
        inst,
        ptr::null(),
    );
    if dlg.is_null() {
        DeleteObject(dlg_st.bg_brush as HGDIOBJ);
        return;
    }
    SetWindowLongPtrW(dlg, GWLP_USERDATA, &mut dlg_st as *mut RenameDlg as isize);
    winrust_common::disable_dwm_transitions(dlg);
    let _ = windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(dlg, 33, &2i32 as *const _ as _, 4);

    let eh = sc(20);
    let ey = (box_h - eh) / 2;
    let ed = CreateWindowExW(
        0,
        w("EDIT").as_ptr(),
        w(&old_name).as_ptr(),
        WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
        sc(8),
        ey,
        (box_w - sc(16)).max(40),
        eh,
        dlg,
        ptr::null_mut(),
        inst,
        ptr::null(),
    );
    if ed.is_null() {
        DestroyWindow(dlg);
        DeleteObject(dlg_st.bg_brush as HGDIOBJ);
        return;
    }
    if FONTS.get().0 == 0 { FONTS.set((font(14, 400, ui_face()), font(13, 400, ui_face()))); }
    SendMessageW(ed, WM_SETFONT, FONTS.get().0 as usize, 1);

    winrust_common::fg::force(dlg);
    SetFocus(ed);
    let sel_end = if !is_dir {
        old_name.rfind('.').filter(|&p| p > 0).map_or(-1isize, |p| old_name[..p].encode_utf16().count() as isize)
    } else {
        -1isize
    };
    SendMessageW(ed, EM_SETSEL, 0, sel_end);

    let mut msg: MSG = std::mem::zeroed();
    while !dlg_st.done && GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
        if msg.hwnd == ed && msg.message == WM_KEYDOWN {
            if msg.wParam == 0x0D {
                dlg_st.commit = true;
                dlg_st.done = true;
                break;
            }
            if msg.wParam == 0x1B {
                dlg_st.commit = false;
                dlg_st.done = true;
                break;
            }
        }
        if msg.hwnd == ed && msg.message == WM_CHAR && (msg.wParam == 0x0D || msg.wParam == 0x1B) {
            continue;
        }
        if msg.hwnd == ed && msg.message == WM_CHAR && msg.wParam == 0x7F {
            crate::delete_word(ed);
            continue;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    let new_name = if dlg_st.commit {
        let n = GetWindowTextLengthW(ed) as usize;
        WBUF.with_borrow_mut(|buf| {
            buf.resize(n + 1, 0);
            let got = GetWindowTextW(ed, buf.as_mut_ptr(), n as i32 + 1) as usize;
            String::from_utf16_lossy(&buf[..got]).trim().to_string()
        })
    } else {
        String::new()
    };

    SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
    DestroyWindow(dlg);
    DeleteObject(dlg_st.bg_brush as HGDIOBJ);
    if !list.is_null() {
        SetFocus(list);
    }
    if dlg_st.commit && !new_name.is_empty() && new_name != old_name && !new_name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        crate::commit_rename(owner, idx, &new_name);
    }
}

fn drive_label_cap(root: &str) -> (String, Option<(u64, u64)>) {
    let letter = root.chars().next().unwrap_or('C');
    let wr = w(root);
    let mut vol = [0u16; 64];
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW(wr.as_ptr(), vol.as_mut_ptr(), 64, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0) };
    let vname = if ok != 0 { wstr(vol.as_ptr()) } else { String::new() };
    let base = if vname.is_empty() { "Local Disk" } else { &vname };
    let (mut free, mut total) = (0u64, 0u64);
    let has_cap = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wr.as_ptr(), &mut free, &mut total, ptr::null_mut()) } != 0 && total > 0;
    (format!("{base} ({letter}:)"), has_cap.then_some((free, total)))
}

unsafe fn draw_cap_bar(dc: HDC, bar: RECT, free: u64, total: u64, base_bg: u32, track_mix: f32) {
    let used = (1.0 - free as f32 / total as f32).clamp(0.0, 1.0);
    let g = ex_glass();
    if g == 0 {
        fill(dc, bar, mix(base_bg, pal().text, track_mix), sc(4));
    } else {
        fill_alpha(dc, bar, mix(base_bg, pal().text, 0.22), sc(4), 120);
    }
    let fw = ((bar.right - bar.left) as f32 * used) as i32;
    let col = if used > 0.88 { winrust_common::style::BAD } else { pal().accent };
    fill(dc, rc(bar.left, bar.top, bar.left + fw.max(sc(4)), bar.bottom), col, sc(4));
}

unsafe fn draw_vthumb(dc: HDC, cr: RECT, tot_h: i32, scroll: i32, max_s: i32, bg: u32, min_h: i32, pad: i32, right_in: i32, w: i32, rad: i32) {
    if max_s <= 0 || cr.bottom <= min_h { return; }
    let th = ((cr.bottom as f32 * cr.bottom as f32 / tot_h.max(1) as f32) as i32).clamp(min_h, cr.bottom - pad * 2);
    let ty = ((cr.bottom - th - pad * 2) as f32 * (scroll as f32 / max_s as f32)) as i32 + pad;
    fill_alpha(dc, rc(cr.right - right_in - w, ty, cr.right - right_in, ty + th), mix(bg, pal().text, 0.42), rad, if ex_glass() == 0 { 255 } else { 150 });
}

fn pc_sec_key(name: &str) -> String {
    name.trim_start_matches('\0').split(" (").next().unwrap_or("").to_string()
}

pub fn pc_selected() -> Option<usize> {
    usize::try_from(PC_SEL.get()).ok()
}

pub fn reset_pc() {
    PC_SEL.set(-1);
    PC_SCROLL.set(0);
    ROWHOT.set(-1);
}

fn friendly_date(ft: u64) -> String {
    thread_local! {
        static DAY_CACHE: RefCell<(u64, String, String)> = const { RefCell::new((0, String::new(), String::new())) };
    }
    let s = date_text(ft);
    if s.len() < 16 {
        return s;
    }
    let mut now: windows_sys::Win32::Foundation::FILETIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut now) };
    let now = (now.dwHighDateTime as u64) << 32 | now.dwLowDateTime as u64;
    let min_bucket = now / 600_000_000;
    DAY_CACHE.with_borrow_mut(|c| {
        if c.0 != min_bucket {
            c.0 = min_bucket;
            c.1 = date_text(now);
            c.2 = date_text(now.saturating_sub(864_000_000_000));
        }
        let d = &s[..10];
        if c.1.get(..10) == Some(d) {
            format!("Today, {}", &s[11..])
        } else if c.2.get(..10) == Some(d) {
            format!("Yesterday, {}", &s[11..])
        } else {
            s
        }
    })
}

fn items_text(k: usize) -> String {
    format!("{k} item{}", if k == 1 { "" } else { "s" })
}

pub unsafe fn desk_draw(lp: LPARAM) -> LRESULT {
    let cd = &*(lp as *const NMLVCUSTOMDRAW);
    let list = cd.nmcd.hdr.hwndFrom;
    let dc = cd.nmcd.hdc;
    match cd.nmcd.dwDrawStage {
        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW as isize,
        CDDS_ITEMPREPAINT => {
            let i = cd.nmcd.dwItemSpec;
            let sel = SendMessageW(list, LVM_GETITEMSTATE, i, LVIS_SELECTED as isize) as u32 & LVIS_SELECTED != 0;
            let mut rb = RECT { left: LVIR_BOUNDS as i32, ..std::mem::zeroed() };
            let mut ri = RECT { left: LVIR_ICON as i32, ..std::mem::zeroed() };
            let mut rl = RECT { left: LVIR_LABEL as i32, ..std::mem::zeroed() };
            SendMessageW(list, LVM_GETITEMRECT, i, &mut rb as *mut _ as isize);
            SendMessageW(list, LVM_GETITEMRECT, i, &mut ri as *mut _ as isize);
            SendMessageW(list, LVM_GETITEMRECT, i, &mut rl as *mut _ as isize);
            if sel {
                let pill = rc(rb.left + sc(1), rb.top + sc(1), rb.right - sc(1), rb.bottom - sc(1));
                fill_alpha(dc, pill, 0x00FF_FFFF, sc(12), 38);
            }
            let himl = SendMessageW(list, LVM_GETIMAGELIST, LVSIL_NORMAL as usize, 0);
            if himl != 0 {
                let mut item = LVITEMW { mask: LVIF_IMAGE, iItem: i as i32, ..std::mem::zeroed() };
                if SendMessageW(list, LVM_GETITEMW, 0, &mut item as *mut _ as isize) != 0 && item.iImage >= 0 {
                    let (mut iw, mut ih) = (sc(48), sc(48));
                    ImageList_GetIconSize(himl as _, &mut iw, &mut ih);
                    let ix = ri.left + (ri.right - ri.left - iw) / 2;
                    let iy = ri.top + (ri.bottom - ri.top - ih) / 2;
                    ImageList_Draw(himl as _, item.iImage, dc, ix, iy, ILD_TRANSPARENT);
                }
            }
            let mut buf = [0u16; 260];
            let mut item = LVITEMW { mask: LVIF_TEXT, iItem: i as i32, pszText: buf.as_mut_ptr(), cchTextMax: buf.len() as i32, ..std::mem::zeroed() };
            let n = SendMessageW(list, LVM_GETITEMTEXTW, i, &mut item as *mut _ as isize) as i32;
            if n > 0 {
                SetBkMode(dc, TRANSPARENT as i32);
                let fmt = DT_CENTER | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS;
                let pad = sc(2);
                let mut rt = rc(rl.left + pad, rl.top, rl.right - pad, rl.bottom);
                let mut rs = rc(rt.left, rt.top + 1, rt.right, rt.bottom + 1);
                SetTextColor(dc, 0x0000_0000);
                DrawTextW(dc, buf.as_ptr(), n, &mut rs, fmt);
                SetTextColor(dc, 0x00FF_FFFF);
                DrawTextW(dc, buf.as_ptr(), n, &mut rt, fmt);
            }
            CDRF_SKIPDEFAULT as isize
        }
        _ => CDRF_DODEFAULT as isize,
    }
}



unsafe fn draw_empty_state(dc: HDC, cr: RECT, hdr_b: i32) {
    let mut ef = EMPTY_FONT.get();
    if ef == 0 {
        ef = font(38, 400, winrust_common::style::icon_face());
        EMPTY_FONT.set(ef);
    }
    if FONTS.get().0 == 0 { FONTS.set((font(14, 400, ui_face()), font(13, 400, ui_face()))); }
    SetBkMode(dc, TRANSPARENT as i32);
    let cx = cr.right / 2;
    let cy = hdr_b + ((cr.bottom - hdr_b) / 2).max(sc(80));
    let ico_rc = rc(cx - sc(28), cy - sc(42), cx + sc(28), cy + sc(10));
    let of = SelectObject(dc, ef as HFONT);
    let is_search = SEARCHING.with_borrow(|s| s.is_some());
    text(dc, if is_search { "\u{E721}" } else { "\u{E8B7}" }, ico_rc, pal().accent, DT_CENTER);
    SelectObject(dc, FONTS.get().0 as HFONT);
    let msg = if is_search { "Nothing found" } else { "This folder is empty" };
    text(dc, msg, rc((cx - sc(160)).max(sc(20)), cy + sc(16), (cx + sc(160)).min(cr.right - sc(20)), cy + sc(44)), pal().dim, DT_CENTER);
    SelectObject(dc, of);
}

fn col_widths(w: i32) -> [i32; 4] {
    let cw = (w - sc(20)).max(sc(120));
    let (c1, c2, c3) = if cw >= sc(560) {
        let c1 = (cw * 20 / 100).clamp(sc(120), sc(170));
        let c2 = (cw * 16 / 100).clamp(sc(100), sc(148));
        let c3 = (cw * 12 / 100).clamp(sc(74), sc(106));
        (c1, c2, c3)
    } else {
        (cw * 22 / 100, cw * 18 / 100, cw * 14 / 100)
    };
    let c0 = (cw - c1 - c2 - c3).max(sc(80).min(cw));
    let sum = c0 + c1 + c2 + c3;
    let c0 = if sum > cw { (c0 - (sum - cw)).max(0) } else { c0 };
    [c0, c1, c2, c3]
}

unsafe fn draw_detail_row(dc: HDC, list: HWND, cr: RECT, i: usize, r: RECT) {
    let row = ST.with(|c| {
        let st = c.try_borrow().ok()?;
        let is_pc = st.dir == Path::new(crate::THIS_PC_KEY);
        let row = st.rows.get(i)?;
        let cut = !row.hdr && !is_pc && crate::is_cut_row(&st.dir, &row.name);
        let dir = (row.icon < 0 && !row.hdr).then(|| st.dir.clone());
        Some((dir, row.name.clone(), row.dir, row.time, row.size, row.icon, row.hdr, is_pc, cut))
    });
    let Some((dir, name, is_dir, time, size, mut icon, hdr, is_this_pc, cut)) = row else { return };
    if let Some(dir) = dir {
        icon = crate::row_icon_fast(&dir, i, &name, is_dir);
        ST.with(|c| {
            if let Ok(mut st) = c.try_borrow_mut() {
                if let Some(rr) = st.rows.get_mut(i) {
                    if rr.icon < 0 && !rr.hdr && rr.name == name {
                        rr.icon = icon;
                    }
                }
            }
        });
    }
    let glass = ex_glass();
    if hdr {
        if FONTS.get().0 == 0 { FONTS.set((font(14, 600, ui_face()), font(13, 400, ui_face()))); }
        SetBkMode(dc, TRANSPARENT as i32);
        let of = SelectObject(dc, FONTS.get().0 as HFONT);
        let hdr_pill = rc(sc(18), r.top + sc(6), cr.right - sc(22), r.bottom - sc(4));
        fill_alpha(dc, hdr_pill, mix(listbg(), pal().accent, 0.12), sc(8), if glass == 0 { 255 } else { 125 });
        text(dc, &name[1..], rc(hdr_pill.left + sc(12), hdr_pill.top, hdr_pill.right - sc(12), hdr_pill.bottom), pal().accent, DT_LEFT);
        SelectObject(dc, of);
        return;
    }
    let sel = DETAILS_SEL.with_borrow(|s| s.contains(&i));
    let hot = ROWHOT.get() == i as isize;
    let focus = GetFocus() == list;
    let pill = rc(sc(14), r.top + sc(2), cr.right - sc(20), r.bottom - sc(2));
    if sel || hot || (i & 1 == 1) {
        let (bg, a) = match (sel, focus) {
            (true, true) => (mix(listbg(), pal().accent, if hot { 0.28 } else { 0.20 }), if glass == 0 { 255 } else { 185 }),
            (true, false) => (mix(listbg(), pal().text, 0.12), if glass == 0 { 255 } else { 155 }),
            _ if hot => (mix(listbg(), pal().text, 0.08), if glass == 0 { 255 } else { 135 }),
            _ => (mix(listbg(), pal().text, 0.025), if glass == 0 { 255 } else { 52 }),
        };
        fill_alpha(dc, pill, bg, sc(10), a);
    }
    if sel {
        fill(dc, rc(pill.left + sc(2), pill.top + sc(7), pill.left + sc(5), pill.bottom - sc(7)), if focus { pal().accent } else { pal().dim }, sc(4));
    }
    let cw = col_widths(cr.right);
    let x0 = sc(12);
    let x = [x0, x0 + cw[0], x0 + cw[0] + cw[1], x0 + cw[0] + cw[1] + cw[2]];
    let himl = SendMessageW(list, LVM_GETIMAGELIST, LVSIL_SMALL as usize, 0);
    let (mut iw, mut ih) = (sc(18), sc(18));
    if himl != 0 {
        ImageList_GetIconSize(himl as _, &mut iw, &mut ih);
    }
    let ix = x[0] + sc(14);
    let iy = (r.top + r.bottom - ih) / 2;
    if himl != 0 && icon >= 0 {
        draw_himl_alpha(dc, himl as _, icon, ix, iy, iw, ih, cut);
    } else {
        let mut fg = LIST_ICO_FONT.get();
        if fg == 0 {
            fg = font(15, 400, winrust_common::style::icon_face());
            LIST_ICO_FONT.set(fg);
        }
        let old_f = SelectObject(dc, fg as HFONT);
        SetBkMode(dc, TRANSPARENT as i32);
        let gcol = if is_dir { 0x001E_B7F7 } else { pal().dim };
        let gcol = if cut { mix(listbg(), gcol, 0.45) } else { gcol };
        text(dc, if is_dir { "\u{E8B7}" } else { "\u{E8A5}" }, rc(x[0] + sc(12), r.top, x[0] + sc(12) + iw + sc(4), r.bottom), gcol, DT_CENTER);
        SelectObject(dc, old_f);
    }
    if FONTS.get().0 == 0 { FONTS.set((font(14, 400, ui_face()), font(13, 400, ui_face()))); }
    let (f_name, f_det) = FONTS.get();
    SetBkMode(dc, TRANSPARENT as i32);
    let of = SelectObject(dc, f_name as HFONT);
    let p = Path::new(&name);
    let hit_of_search = p.is_absolute() && !is_this_pc;
    let drive_info = if is_this_pc && name.len() == 3 && name.ends_with(":\\") {
        Some(drive_label_cap(&name))
    } else {
        None
    };
    let shown = if let Some((dn, _)) = &drive_info {
        dn.clone()
    } else if p.is_absolute() {
        p.file_name().map_or(name.clone(), |n| n.to_string_lossy().into_owned())
    } else {
        name.clone()
    };
    text(dc, &shown, rc(x[0] + sc(16) + iw + sc(12), r.top, x[1] - sc(8), r.bottom), if cut { mix(listbg(), pal().text, 0.48) } else { pal().text }, DT_LEFT);
    SelectObject(dc, f_det as HFONT);
    let dim = if sel { mix(pal().dim, pal().text, 0.55) } else { pal().dim };
    if let Some((_, Some((free, total)))) = drive_info {
        let bar = rc(x[1] + sc(10), (r.top + r.bottom) / 2 - sc(4), (x[2] - sc(12)).max(x[1] + sc(50)), (r.top + r.bottom) / 2 + sc(4));
        draw_cap_bar(dc, bar, free, total, listbg(), 0.16);
        text(dc, &format!("{} free of {}", fmt_cap(free), fmt_cap(total)), rc(x[2] + sc(10), r.top, x[3] - sc(8), r.bottom), dim, DT_LEFT);
    } else {
        text(dc, &friendly_date(time), rc(x[1] + sc(10), r.top, x[2] - sc(8), r.bottom), dim, DT_LEFT);
        let kind = if hit_of_search { p.parent().map_or(String::new(), |d| d.to_string_lossy().into_owned()) } else if is_dir { String::new() } else { type_text(&name, is_dir) };
        if !hit_of_search {
            if !kind.is_empty() {
                text(dc, &kind, rc(x[2] + sc(10), r.top, x[3] - sc(8), r.bottom), dim, DT_LEFT);
            }
        } else {
            text(dc, &kind, rc(x[2] + sc(10), r.top, x[3] - sc(8), r.bottom), dim, DT_LEFT | DT_PATH_ELLIPSIS);
        }
        if !is_dir { text(dc, &size_text(size), rc(x[3], r.top, x[3] + cw[3] - sc(24), r.bottom), dim, DT_RIGHT); }
    }
    SelectObject(dc, of);
}

pub fn reset_details(reset_scroll: bool) {
    DETAILS_SEL.with_borrow_mut(|s| s.clear());
    DETAILS_FOCUS.set(-1);
    DETAILS_ANCHOR.set(-1);
    ROWHOT.set(-1);
    DETAILS_HDR_HOT.set(-1);
    DETAILS_DRAG.set(None);
    DETAILS_PENDING_CLICK.set(None);
    DETAILS_SBAR.set(None);
    if reset_scroll {
        DETAILS_SCROLL.set(0);
    }
}

pub fn details_selected_indices() -> Vec<usize> {
    let mut v: Vec<usize> = DETAILS_SEL.with_borrow(|s| s.iter().copied().collect());
    v.sort_unstable();
    v
}

pub fn details_first_selected() -> Option<usize> {
    DETAILS_SEL.with_borrow(|s| s.iter().min().copied())
}

pub unsafe fn details_ensure_visible(list: HWND, idx: usize) {
    if crate::THUMBS.load(Relaxed) {
        return grid_ensure_visible(list, idx);
    }
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    let hdr_h = sc(HDR_H) + sc(6);
    let rh = sc(ROW_H);
    let vis_h = (cr.bottom - hdr_h - sc(10)).max(1);
    let y0 = idx as i32 * rh;
    let y1 = y0 + rh;
    let mut s = DETAILS_SCROLL.get();
    if y0 < s {
        s = y0;
    } else if y1 > s + vis_h {
        s = y1 - vis_h;
    }
    DETAILS_SCROLL.set(s.clamp(0, details_max_scroll(list)));
}

pub unsafe fn details_select_only(list: HWND, idx: usize) {
    DETAILS_SEL.with_borrow_mut(|s| {
        s.clear();
        s.insert(idx);
    });
    DETAILS_FOCUS.set(idx as isize);
    DETAILS_ANCHOR.set(idx as isize);
    details_ensure_visible(list, idx);
    InvalidateRect(list, ptr::null(), 0);
}

pub unsafe fn details_select_all(list: HWND) {
    ST.with_borrow(|st| {
        DETAILS_SEL.with_borrow_mut(|s| {
            s.clear();
            for (i, r) in st.rows.iter().enumerate() {
                if !r.hdr { s.insert(i); }
            }
        });
    });
    InvalidateRect(list, ptr::null(), 0);
}

pub unsafe fn details_set_selected(list: HWND, indices: &[usize], focus: Option<usize>) {
    DETAILS_SEL.with_borrow_mut(|s| {
        s.clear();
        for &i in indices { s.insert(i); }
    });
    if let Some(f) = focus.or_else(|| indices.first().copied()) {
        DETAILS_FOCUS.set(f as isize);
        DETAILS_ANCHOR.set(f as isize);
        details_ensure_visible(list, f);
    }
    InvalidateRect(list, ptr::null(), 0);
}

fn details_max_scroll(list: HWND) -> i32 {
    if crate::THUMBS.load(Relaxed) {
        return grid_max_scroll(list);
    }
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(list, &mut cr) };
    let cnt = ST.with(|c| c.try_borrow().map_or(0, |s| s.rows.len()));
    let tot_h = cnt as i32 * sc(ROW_H);
    let vis_h = (cr.bottom - sc(HDR_H) - sc(18)).max(0);
    (tot_h - vis_h).max(0)
}

fn details_hit(list: HWND, x: i32, y: i32) -> Option<usize> {
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(list, &mut cr) };
    let hdr_h = sc(HDR_H) + sc(6);
    if y < hdr_h || y >= cr.bottom - sc(8) || x < sc(12) || x >= cr.right - sc(18) { return None; }
    let idx = ((y - hdr_h + DETAILS_SCROLL.get()) / sc(ROW_H)) as usize;
    ST.with(|c| {
        c.try_borrow().ok().and_then(|s| {
            s.rows.get(idx).filter(|r| !r.hdr).map(|_| idx)
        })
    })
}

fn details_hdr_col(cw: i32, x: i32) -> Option<usize> {
    let w = col_widths(cw);
    let mut cur = sc(12);
    for (k, &width) in w.iter().enumerate() {
        if x >= cur && x < cur + width { return Some(k); }
        cur += width;
    }
    None
}

unsafe fn paint_workspace_canvas(dc: HDC, cr: RECT) {
    let glass = ex_glass();
    let panel = rc(sc(4), sc(4), cr.right - sc(10), cr.bottom - sc(8));
    draw_glass_panel(dc, panel, sc(16), listbg(), glass, false);
}

unsafe fn paint_details(list: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(list, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    if cr.right <= 0 || cr.bottom <= 0 {
        EndPaint(list, &ps);
        return;
    }
    let glass = ex_glass();
    let clear_px = if glass == 0 { argb_col(listbg(), 255) } else { 0 };
    let dc = DETAILS_BUF.with_borrow_mut(|b| b.begin(wdc, cr.right, cr.bottom, clear_px));
    paint_workspace_canvas(dc, cr);
    SetBkMode(dc, TRANSPARENT as i32);

    let hdr_r = rc(sc(14), sc(10), cr.right - sc(20), sc(HDR_H) + sc(4));
    let hdr_b = hdr_r.bottom + sc(2);
    fill_alpha(dc, hdr_r, mix(listbg(), pal().text, 0.05), sc(10), if glass == 0 { 255 } else { 115 });

    let cw = col_widths(cr.right);
    let mut hf = HDR_FONTS.get();
    if hf[0] == 0 {
        hf = [font(13, 400, ui_face()), font(13, 600, ui_face())];
        HDR_FONTS.set(hf);
    }
    let of = SelectObject(dc, hf[0] as HFONT);
    let titles = ["Name", "Date modified", "Type", "Size"];
    let sort_col = SORT_COL.load(Relaxed);
    let sort_asc = SORT_ASC.load(Relaxed);
    let hot_hdr = DETAILS_HDR_HOT.get();
    let mut hx = sc(12);
    for (k, &title) in titles.iter().enumerate() {
        let r = rc(hx, hdr_r.top + sc(2), hx + cw[k], hdr_r.bottom - sc(2));
        if hot_hdr == k as i8 {
            fill_alpha(dc, rc(r.left + sc(3), r.top + sc(2), r.right - sc(3), r.bottom - sc(2)), mix(listbg(), pal().accent, 0.14), sc(7), if glass == 0 { 255 } else { 150 });
        }
        let sorted = sort_col == k;
        SelectObject(dc, if sorted { hf[1] } else { hf[0] } as HFONT);
        let arrow = if !sorted { "" } else if sort_asc { "  \u{2191}" } else { "  \u{2193}" };
        let (align, rpad) = if k == 3 { (DT_RIGHT, sc(18)) } else { (DT_LEFT, sc(12)) };
        text(dc, &format!("{title}{arrow}"), rc(r.left + sc(12), r.top, r.right - rpad, r.bottom), if sorted { pal().accent } else { pal().dim }, align);
        hx += cw[k];
    }
    SelectObject(dc, of);

    let cnt = ST.with(|c| c.try_borrow().map_or(0, |s| s.rows.len()));
    if cnt == 0 {
        draw_empty_state(dc, cr, hdr_b);
    } else {
        let rh = sc(ROW_H);
        let tot_h = cnt as i32 * rh;
        let vis_h = (cr.bottom - hdr_b - sc(10)).max(0);
        let max_s = (tot_h - vis_h).max(0);
        let scroll = DETAILS_SCROLL.get().clamp(0, max_s);
        DETAILS_SCROLL.set(scroll);
        let fg = EX_G.get();
        if !fg.is_null() {
            let clip_r = rc(sc(6), hdr_b, cr.right - sc(12), cr.bottom - sc(10));
            let clip_p = round_path_rect(clip_r, 0.0);
            if !clip_p.is_null() {
                GdipSetClipPath(fg, clip_p, CombineModeReplace);
                GdipDeletePath(clip_p);
            }
        }
        let first = (scroll / rh).max(0) as usize;
        for i in first..cnt {
            let y = hdr_b + i as i32 * rh - scroll;
            if y >= cr.bottom - sc(10) { break; }
            if y + rh <= hdr_b { continue; }
            draw_detail_row(dc, list, cr, i, rc(0, y, cr.right, y + rh));
        }
        if !EX_G.get().is_null() {
            GdipResetClip(EX_G.get());
        }
        if max_s > 0 && vis_h > sc(24) {
            let th = ((vis_h as f32 * vis_h as f32 / tot_h.max(1) as f32) as i32).clamp(sc(24), vis_h - sc(8));
            let ty = hdr_b + sc(4) + ((vis_h - th - sc(8)) as f32 * (scroll as f32 / max_s as f32)) as i32;
            fill_alpha(dc, rc(cr.right - sc(16), ty, cr.right - sc(13), ty + th), mix(listbg(), pal().text, 0.45), sc(3), if glass == 0 { 255 } else { 155 });
        }
    }
    present_alpha(wdc, 0, 0, cr.right, cr.bottom, dc, glass);
    EndPaint(list, &ps);
}

fn grid_cols_for(cw: i32) -> (i32, i32, i32, i32, i32) {
    let pad = sc(16);
    let gap = sc(10);
    let avail = (cw - pad * 2 - sc(10)).max(sc(140));
    let cols = (avail / sc(152)).clamp(2, 8);
    let tw = ((avail - (cols - 1) * gap) / cols).max(sc(104));
    let th = sc(152);
    (cols, tw, th, gap, pad)
}

fn grid_layout(cw: i32, rows: &[Row]) -> (Vec<(usize, RECT)>, i32) {
    let (cols, tw, th, gap, pad) = grid_cols_for(cw);
    let mut out = Vec::with_capacity(rows.len());
    let mut y = sc(14);
    let mut col = 0;
    for (i, r) in rows.iter().enumerate() {
        if r.hdr {
            if col > 0 {
                y += th + gap;
                col = 0;
            }
            out.push((i, rc(pad, y, (cw - pad - sc(12)).max(pad + sc(80)), y + sc(30))));
            y += sc(36);
        } else {
            let x = pad + col * (tw + gap);
            out.push((i, rc(x, y, x + tw, y + th)));
            col += 1;
            if col >= cols {
                col = 0;
                y += th + gap;
            }
        }
    }
    if col > 0 {
        y += th + gap;
    }
    (out, y + sc(10))
}

fn grid_max_scroll(list: HWND) -> i32 {
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(list, &mut cr) };
    let tot = ST.with(|c| c.try_borrow().map_or(0, |s| grid_layout(cr.right, &s.rows).1));
    (tot - (cr.bottom - sc(10)).max(0)).max(0)
}

unsafe fn grid_ensure_visible(list: HWND, idx: usize) {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    let r0 = ST.with(|c| c.try_borrow().ok().and_then(|s| grid_layout(cr.right, &s.rows).0.into_iter().find(|&(i, _)| i == idx).map(|(_, r)| r)));
    let Some(r) = r0 else { return };
    let vis_h = (cr.bottom - sc(16)).max(1);
    let mut s = DETAILS_SCROLL.get();
    if r.top - sc(8) < s {
        s = (r.top - sc(8)).max(0);
    } else if r.bottom + sc(8) > s + vis_h {
        s = r.bottom + sc(8) - vis_h;
    }
    DETAILS_SCROLL.set(s.clamp(0, grid_max_scroll(list)));
}

fn grid_hit(list: HWND, x: i32, y: i32) -> Option<usize> {
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(list, &mut cr) };
    if y < sc(6) || y >= cr.bottom - sc(8) || x < sc(6) || x >= cr.right - sc(18) { return None; }
    let scroll = DETAILS_SCROLL.get();
    ST.with(|c| {
        c.try_borrow().ok().and_then(|s| {
            grid_layout(cr.right, &s.rows).0.into_iter().find(|&(idx, ref r)| {
                !s.rows[idx].hdr && x >= r.left && x < r.right && y + scroll >= r.top && y + scroll < r.bottom
            }).map(|(i, _)| i)
        })
    })
}

unsafe fn paint_grid(list: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(list, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    if cr.right <= 0 || cr.bottom <= 0 {
        EndPaint(list, &ps);
        return;
    }
    let glass = ex_glass();
    let clear_px = if glass == 0 { argb_col(listbg(), 255) } else { 0 };
    let dc = DETAILS_BUF.with_borrow_mut(|b| b.begin(wdc, cr.right, cr.bottom, clear_px));
    paint_workspace_canvas(dc, cr);
    SetBkMode(dc, TRANSPARENT as i32);

    if FONTS.get().0 == 0 { FONTS.set((font(14, 600, ui_face()), font(12, 400, ui_face()))); }
    let (f_name, f_sub) = FONTS.get();
    let mut gf = GRID_ICO_FONT.get();
    if gf == 0 {
        gf = font(11, 600, winrust_common::style::icon_face());
        GRID_ICO_FONT.set(gf);
    }
    let mut mf = GRID_META_FONT.get();
    if mf == 0 {
        mf = font(11, 600, ui_face());
        GRID_META_FONT.set(mf);
    }

    let snap = ST.with(|c| {
        c.try_borrow().ok().map(|s| {
            let is_pc = s.dir == Path::new(crate::THIS_PC_KEY);
            let mut items = Vec::with_capacity(s.rows.len());
            for row in &s.rows {
                let cut = !row.hdr && !is_pc && crate::is_cut_row(&s.dir, &row.name);
                items.push((row.name.clone(), row.dir, row.size, row.icon, row.thumb, row.hdr, cut));
            }
            let layout = grid_layout(cr.right, &s.rows);
            (s.dir.clone(), items, layout.0, layout.1)
        })
    });
    let of = SelectObject(dc, f_name as HFONT);
    if let Some((dir, rows, rects, tot_h)) = snap {
        if rows.is_empty() {
            draw_empty_state(dc, cr, sc(8));
        } else {
            let vis_h = (cr.bottom - sc(14)).max(1);
            let max_s = (tot_h - vis_h).max(0);
            let scroll = DETAILS_SCROLL.get().clamp(0, max_s);
            DETAILS_SCROLL.set(scroll);
            let hot = ROWHOT.get();
            let focus = GetFocus() == list;
            let il_xl = ensure_il_xl();
            let fg = EX_G.get();
            if !fg.is_null() {
                let clip_p = round_path_rect(rc(sc(6), sc(6), cr.right - sc(12), cr.bottom - sc(10)), sc(14) as f32);
                if !clip_p.is_null() {
                    GdipSetClipPath(fg, clip_p, CombineModeReplace);
                    GdipDeletePath(clip_p);
                }
            }
            let mut reqs = Vec::new();
            let mut icon_updates = Vec::new();
            for (idx, r0) in rects {
                let r = rc(r0.left, r0.top - scroll, r0.right, r0.bottom - scroll);
                if r.bottom < sc(4) || r.top > cr.bottom - sc(8) { continue; }
                let (ref name, is_dir, size, mut icon, thumb, hdr, cut) = rows[idx];
                if hdr {
                    let hp = rc(r.left, r.top + sc(2), r.right, r.bottom - sc(2));
                    fill_alpha(dc, hp, mix(listbg(), pal().accent, 0.14), sc(8), if glass == 0 { 255 } else { 130 });
                    SelectObject(dc, f_name as HFONT);
                    text(dc, &name[1..], rc(hp.left + sc(12), hp.top, hp.right - sc(12), hp.bottom), pal().accent, DT_LEFT);
                    continue;
                }
                if thumb == -2 {
                    reqs.push((idx, dir.join(name)));
                }
                if icon < 0 && thumb < 0 {
                    icon = crate::row_icon_fast(&dir, idx, name, is_dir);
                    icon_updates.push((idx, icon));
                }
                let sel = DETAILS_SEL.with_borrow(|s| s.contains(&idx));
                let is_hot = hot == idx as isize;
                if sel || is_hot {
                    let (card_col, card_a) = match (sel, focus) {
                        (true, true) => (mix(listbg(), pal().accent, if is_hot { 0.28 } else { 0.20 }), if glass == 0 { 255 } else { 190 }),
                        (true, false) => (mix(listbg(), pal().text, 0.14), if glass == 0 { 255 } else { 160 }),
                        _ => (mix(listbg(), pal().text, 0.09), if glass == 0 { 255 } else { 135 }),
                    };
                    fill_alpha(dc, r, card_col, sc(14), card_a);
                }

                let stage = rc(r.left + sc(10), r.top + sc(10), r.right - sc(10), r.top + sc(94));

                let mut drew_thumb = false;
                if thumb >= 0 {
                    drew_thumb = draw_thumb_alpha(thumb, rc(stage.left + sc(4), stage.top + sc(4), stage.right - sc(4), stage.bottom - sc(4)), sc(9), cut);
                }
                if !drew_thumb {
                    let cx = (stage.left + stage.right) / 2;
                    let cy = (stage.top + stage.bottom) / 2;
                    let halo = rc(cx - sc(26), cy - sc(26), cx + sc(26), cy + sc(26));
                    let isz = sc(44);
                    if il_xl != 0 && icon >= 0 {
                        draw_himl_alpha(dc, il_xl as _, icon, cx - isz / 2, cy - isz / 2, isz, isz, cut);
                    } else {
                        let mut ef = EMPTY_FONT.get();
                        if ef == 0 {
                            ef = font(32, 400, winrust_common::style::icon_face());
                            EMPTY_FONT.set(ef);
                        }
                        SelectObject(dc, ef as HFONT);
                        text(dc, if is_dir { "\u{E8B7}" } else { "\u{E8A5}" }, halo, if is_dir { 0x001E_B7F7 } else { pal().dim }, DT_CENTER);
                    }
                }

                let _ = (mf, gf);
                if sel {
                    let chk = rc(r.right - sc(28), r.top + sc(14), r.right - sc(12), r.top + sc(30));
                    fill_alpha(dc, chk, pal().accent, sc(8), 235);
                    SelectObject(dc, gf as HFONT);
                    text(dc, "\u{E73E}", chk, rgb(255, 255, 255), DT_CENTER);
                }

                let lbl_rc = rc(r.left + sc(8), r.top + sc(98), r.right - sc(8), r.bottom - sc(22));
                SelectObject(dc, f_sub as HFONT);
                let p_name = Path::new(name).file_name().map_or(name.as_str(), |n| n.to_str().unwrap_or(name.as_str()));
                text_wrap(dc, p_name, lbl_rc, if cut { mix(listbg(), pal().text, 0.45) } else { pal().text });

                let meta = if is_dir { "Folder".to_string() } else { size_text(size) };
                SelectObject(dc, mf as HFONT);
                text(dc, &meta, rc(r.left + sc(8), r.bottom - sc(21), r.right - sc(8), r.bottom - sc(5)), pal().dim, DT_CENTER);
            }
            if !EX_G.get().is_null() {
                GdipResetClip(EX_G.get());
            }
            if !reqs.is_empty() || !icon_updates.is_empty() {
                ST.with(|c| {
                    if let Ok(mut st) = c.try_borrow_mut() {
                        for (idx, _) in &reqs {
                            if let Some(rr) = st.rows.get_mut(*idx) {
                                if rr.thumb == -2 { rr.thumb = -1; }
                            }
                        }
                        for (idx, ic) in icon_updates {
                            if let Some(rr) = st.rows.get_mut(idx) {
                                if rr.icon < 0 { rr.icon = ic; }
                            }
                        }
                    }
                });
                for (idx, p) in reqs {
                    crate::request_thumb(idx, p);
                }
            }
            if max_s > 0 && vis_h > sc(24) {
                let th = ((vis_h as f32 * vis_h as f32 / tot_h.max(1) as f32) as i32).clamp(sc(24), vis_h - sc(8));
                let ty = sc(8) + ((vis_h - th - sc(8)) as f32 * (scroll as f32 / max_s as f32)) as i32;
                fill_alpha(dc, rc(cr.right - sc(16), ty, cr.right - sc(13), ty + th), mix(listbg(), pal().text, 0.45), sc(3), if glass == 0 { 255 } else { 155 });
            }
        }
    }
    present_alpha(wdc, 0, 0, cr.right, cr.bottom, dc, glass);
    SelectObject(dc, of);
    EndPaint(list, &ps);
}

unsafe fn ensure_il_xl() -> isize {
    let mut il_xl = IL_XL.get();
    if il_xl == 0 {
        il_xl = windows::Win32::UI::Shell::SHGetImageList::<windows::Win32::UI::Controls::IImageList>(windows::Win32::UI::Shell::SHIL_EXTRALARGE as i32)
            .ok()
            .map(|l| windows::core::Interface::into_raw(l) as isize)
            .unwrap_or(0);
        IL_XL.set(il_xl);
    }
    il_xl
}

pub unsafe fn sync_details_layout(list: HWND, _n: usize, reset_top: bool) {
    if list.is_null() { return; }
    let hdr = SendMessageW(list, LVM_GETHEADER, 0, 0) as HWND;
    if !hdr.is_null() { ShowWindow(hdr, SW_HIDE); }
    reset_details(reset_top);
    DETAILS_SCROLL.set(DETAILS_SCROLL.get().clamp(0, details_max_scroll(list)));
    InvalidateRect(list, ptr::null(), 0);
}

fn this_pc_layout(cw: i32, rows: &[Row]) -> (Vec<(RECT, usize, bool)>, i32) {
    let avail = (cw - sc(44)).max(sc(180));
    let cols = (avail / sc(264)).clamp(1, 4);
    let gap = sc(12);
    let tw = ((avail - (cols - 1) * gap) / cols).max(sc(180));
    let th = sc(74);
    let mut out = Vec::with_capacity(rows.len());
    let mut y = sc(14);
    let mut col = 0;
    let mut in_grid = false;
    let mut hidden = false;
    PC_COLLAPSED.with_borrow(|collapsed| {
        for (i, r) in rows.iter().enumerate() {
            if r.hdr {
                if in_grid && col > 0 {
                    y += th + sc(10);
                }
                if i > 0 {
                    y += sc(10);
                }
                out.push((rc(sc(18), y, (cw - sc(24)).max(sc(100)), y + sc(32)), i, true));
                y += sc(38);
                col = 0;
                in_grid = false;
                hidden = collapsed.contains(&pc_sec_key(&r.name));
            } else if !hidden {
                let x = sc(18) + col * (tw + gap);
                out.push((rc(x, y, x + tw, y + th), i, false));
                col += 1;
                if col >= cols {
                    col = 0;
                    y += th + sc(10);
                }
                in_grid = true;
            }
        }
    });
    if in_grid && col > 0 {
        y += th + sc(10);
    }
    (out, y + sc(14))
}

fn pc_hit(h: HWND, x: i32, y: i32) -> Option<(usize, bool)> {
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(h, &mut cr) };
    let scroll = PC_SCROLL.get();
    ST.with(|c| {
        c.try_borrow().ok().and_then(|s| {
            this_pc_layout(cr.right, &s.rows)
                .0
                .into_iter()
                .find(|(r, _, _)| x >= r.left && x < r.right && y + scroll >= r.top && y + scroll < r.bottom)
                .map(|(_, i, hdr)| (i, hdr))
        })
    })
}

fn pc_max_scroll(h: HWND) -> i32 {
    let mut cr: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(h, &mut cr) };
    ST.with(|c| c.try_borrow().map_or(0, |s| (this_pc_layout(cr.right, &s.rows).1 - cr.bottom).max(0)))
}

unsafe fn paint_this_pc(list: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(list, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(list, &mut cr);
    if cr.right <= 0 || cr.bottom <= 0 {
        EndPaint(list, &ps);
        return;
    }
    let glass = ex_glass();
    let clear_px = if glass == 0 { argb_col(listbg(), 255) } else { 0 };
    let dc = PC_BUF.with_borrow_mut(|b| b.begin(wdc, cr.right, cr.bottom, clear_px));
    paint_workspace_canvas(dc, cr);
    SetBkMode(dc, TRANSPARENT as i32);
    let mut pf = PC_FONTS.get();
    if pf[0] == 0 {
        pf = [
            font(14, 600, ui_face()),
            font(13, 600, ui_face()),
            font(12, 400, ui_face()),
            font(12, 400, winrust_common::style::icon_face()),
        ];
        PC_FONTS.set(pf);
    }
    let [f_hdr, f_txt, f_sub, f_ico] = [pf[0] as HFONT, pf[1] as HFONT, pf[2] as HFONT, pf[3] as HFONT];
    let of = SelectObject(dc, f_txt);
    let hot = ROWHOT.get();
    let sel = PC_SEL.get();
    let il_xl = ensure_il_xl();
    let isz = sc(40);
    ST.with(|c| {
        let Ok(st) = c.try_borrow() else { return };
        let (items, tot_h) = this_pc_layout(cr.right, &st.rows);
        let max_s = (tot_h - (cr.bottom - sc(10)).max(0)).max(0);
        let scroll = PC_SCROLL.get().clamp(0, max_s);
        PC_SCROLL.set(scroll);
        let fg = EX_G.get();
        if !fg.is_null() {
            let clip_p = round_path_rect(rc(sc(6), sc(6), cr.right - sc(12), cr.bottom - sc(10)), sc(14) as f32);
            if !clip_p.is_null() {
                GdipSetClipPath(fg, clip_p, CombineModeReplace);
                GdipDeletePath(clip_p);
            }
        }
        for (r0, idx, is_hdr) in items {
            let r = rc(r0.left, r0.top - scroll, r0.right, r0.bottom - scroll);
            if r.bottom < sc(4) || r.top > cr.bottom - sc(8) {
                continue;
            }
            let row = &st.rows[idx];
            if is_hdr {
                let hp = rc(r.left, r.top + sc(2), r.right, r.bottom - sc(2));
                fill_alpha(dc, hp, mix(listbg(), pal().text, if hot == idx as isize { 0.10 } else { 0.05 }), sc(9), if glass == 0 { 255 } else { 125 });
                let collapsed = PC_COLLAPSED.with_borrow(|c| c.contains(&pc_sec_key(&row.name)));
                SelectObject(dc, f_ico);
                text(dc, if collapsed { "\u{E76C}" } else { "\u{E70D}" }, rc(hp.left + sc(8), hp.top, hp.left + sc(26), hp.bottom), pal().accent, DT_CENTER);
                SelectObject(dc, f_hdr);
                text(dc, &row.name[1..], rc(hp.left + sc(28), hp.top, hp.right - sc(8), hp.bottom), pal().text, DT_LEFT);
                continue;
            }
            let is_hot = hot == idx as isize;
            let is_sel = sel == idx as isize;
            let card_col = if is_sel {
                mix(listbg(), pal().accent, if is_hot { 0.28 } else { 0.20 })
            } else if is_hot {
                mix(listbg(), pal().text, 0.10)
            } else {
                mix(listbg(), pal().text, 0.045)
            };
            let card_a = if glass == 0 { 255 } else if is_sel { 195 } else if is_hot { 150 } else { 112 };
            fill_alpha(dc, r, card_col, sc(14), card_a);
            let (title, cap, ico_idx) = PC_INFO.with_borrow_mut(|m| {
                m.entry(row.name.clone()).or_insert_with(|| {
                    let mut fi: SHFILEINFOW = std::mem::zeroed();
                    let ic = if SHGetFileInfoW(w(&row.name).as_ptr(), 0, &mut fi, size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX) != 0 { fi.iIcon } else { -1 };
                    if row.name.len() == 3 && row.name.ends_with(":\\") {
                        let (title, cap) = drive_label_cap(&row.name);
                        (title, cap, ic)
                    } else {
                        let title = Path::new(&row.name).file_name().map_or_else(|| row.name.clone(), |n| n.to_string_lossy().into_owned());
                        (title, None, ic)
                    }
                }).clone()
            });
            let badge = rc(r.left + sc(10), (r.top + r.bottom - sc(50)) / 2, r.left + sc(60), (r.top + r.bottom + sc(50)) / 2);
            if il_xl != 0 && ico_idx >= 0 {
                draw_himl_alpha(dc, il_xl as _, ico_idx, badge.left + sc(5), badge.top + sc(5), isz, isz, false);
            }
            let tx = badge.right + sc(12);
            if let Some((free, total)) = cap {
                SelectObject(dc, f_txt);
                text(dc, &title, rc(tx, r.top + sc(8), r.right - sc(12), r.top + sc(28)), pal().text, DT_LEFT);
                let bar = rc(tx, r.top + sc(34), r.right - sc(12), r.top + sc(42));
                draw_cap_bar(dc, bar, free, total, listbg(), 0.16);
                SelectObject(dc, f_sub);
                text(dc, &format!("{} free of {}", fmt_cap(free), fmt_cap(total)), rc(tx, r.top + sc(46), r.right - sc(12), r.bottom - sc(6)), pal().dim, DT_LEFT);
            } else {
                SelectObject(dc, f_txt);
                text(dc, &title, rc(tx, r.top, r.right - sc(12), r.bottom), pal().text, DT_LEFT);
            }
        }
        if !EX_G.get().is_null() {
            GdipResetClip(EX_G.get());
        }
        draw_vthumb(dc, rc(0, 0, cr.right, cr.bottom - sc(8)), tot_h, scroll, max_s, listbg(), sc(24), sc(10), sc(13), sc(3), sc(3));
    });
    present_alpha(wdc, 0, 0, cr.right, cr.bottom, dc, glass);
    SelectObject(dc, of);
    EndPaint(list, &ps);
}

unsafe fn edge_hit(h: HWND, lp: LPARAM) -> bool {
    let p = GetParent(h);
    if p.is_null() || IsZoomed(p) != 0 { return false; }
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    let mut wr: RECT = std::mem::zeroed();
    GetWindowRect(p, &mut wr);
    let b = sc(6);
    x < wr.left + b || x >= wr.right - b || y < wr.top + b || y >= wr.bottom - b
}

unsafe extern "system" fn list_sub(h: HWND, m: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if m == WM_NCHITTEST && !crate::desk() && edge_hit(h, lp) { return HTTRANSPARENT as isize; }
    let is_pc = ST.with(|c| c.try_borrow().is_ok_and(|s| s.dir == Path::new(crate::THIS_PC_KEY)));
    if is_pc {
        let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
        match m {
            WM_ERASEBKGND => return 1,
            WM_PAINT => { paint_this_pc(h); return 0; }
            WM_MOUSEMOVE => {
                let hit = pc_hit(h, x, y).map_or(-1, |(i, _)| i as isize);
                if ROWHOT.replace(hit) != hit {
                    InvalidateRect(h, ptr::null(), 0);
                }
                if !TRACK_LIST.replace(true) {
                    let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                    TrackMouseEvent(&mut tme);
                }
                return 0;
            }
            WM_MOUSELEAVE => { TRACK_LIST.set(false); ROWHOT.set(-1); InvalidateRect(h, ptr::null(), 0); return 0; }
            WM_LBUTTONDOWN => {
                SetFocus(h);
                match pc_hit(h, x, y) {
                    Some((idx, true)) => {
                        let key = ST.with(|c| c.try_borrow().ok().and_then(|s| s.rows.get(idx).map(|r| pc_sec_key(&r.name))));
                        if let Some(k) = key {
                            PC_COLLAPSED.with_borrow_mut(|c| {
                                if !c.remove(&k) { c.insert(k); }
                            });
                            let next_scroll = PC_SCROLL.get().clamp(0, pc_max_scroll(h));
                            PC_SCROLL.set(next_scroll);
                            let sel = PC_SEL.get();
                            if sel >= 0 {
                                let mut cr: RECT = std::mem::zeroed();
                                GetClientRect(h, &mut cr);
                                let still = ST.with(|c| c.try_borrow().ok().is_some_and(|s| this_pc_layout(cr.right, &s.rows).0.iter().any(|(_, i, hdr)| !hdr && *i as isize == sel)));
                                if !still { PC_SEL.set(-1); }
                            }
                        }
                    }
                    Some((idx, false)) => { PC_SEL.set(idx as isize); }
                    None => { PC_SEL.set(-1); }
                }
                InvalidateRect(h, ptr::null(), 0);
                status_dirty(GetParent(h));
                return 0;
            }
            WM_LBUTTONDBLCLK => {
                if let Some((i, false)) = pc_hit(h, x, y) {
                    PostMessageW(GetParent(h), WM_UI, 22, i as isize);
                }
                return 0;
            }
            WM_RBUTTONDOWN => {
                SetFocus(h);
                match pc_hit(h, x, y) {
                    Some((idx, false)) => { PC_SEL.set(idx as isize); }
                    _ => { PC_SEL.set(-1); }
                }
                InvalidateRect(h, ptr::null(), 0);
                status_dirty(GetParent(h));
                return 0;
            }
            WM_RBUTTONUP => {
                match pc_hit(h, x, y) {
                    Some((idx, false)) => { PC_SEL.set(idx as isize); }
                    _ => { PC_SEL.set(-1); }
                }
                InvalidateRect(h, ptr::null(), 0);
                status_dirty(GetParent(h));
                PostMessageW(GetParent(h), WM_UI, 23, 0);
                return 0;
            }
            WM_CONTEXTMENU => return 0,
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) as u16) as i16 as i32;
                let step = (-delta * sc(48)) / 120;
                let next = (PC_SCROLL.get() + step).clamp(0, pc_max_scroll(h));
                if PC_SCROLL.replace(next) != next {
                    InvalidateRect(h, ptr::null(), 0);
                }
                return 0;
            }
            WM_SIZE => {
                let next = PC_SCROLL.get().clamp(0, pc_max_scroll(h));
                PC_SCROLL.set(next);
            }
            WM_KEYDOWN if wp == 0x0D => {
                let s = PC_SEL.get();
                if s >= 0 {
                    PostMessageW(GetParent(h), WM_UI, 22, s);
                }
                return 0;
            }
            _ => {}
        }
    }
    if m == WM_CONTEXTMENU { return 0; }
    if !crate::desk() {
        let grid_mode = crate::THUMBS.load(Relaxed);
        let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
        let hdr_h = if grid_mode { sc(6) } else { sc(HDR_H) + sc(6) };
        let hit_item = |xx: i32, yy: i32| if grid_mode { grid_hit(h, xx, yy) } else { details_hit(h, xx, yy) };
        match m {
            WM_ERASEBKGND => return 1,
            WM_PAINT => { if grid_mode { paint_grid(h); } else { paint_details(h); } return 0; }
            WM_MOUSEMOVE => {
                if let Some((sy, ss)) = DETAILS_SBAR.get() {
                    let mut cr: RECT = std::mem::zeroed();
                    GetClientRect(h, &mut cr);
                    let max_s = details_max_scroll(h);
                    let vis_h = (cr.bottom - hdr_h - sc(10)).max(1);
                    let next = (ss + (y - sy) * (max_s + vis_h) / vis_h).clamp(0, max_s);
                    if DETAILS_SCROLL.replace(next) != next {
                        InvalidateRect(h, ptr::null(), 0);
                    }
                    return 0;
                }
                if let Some((ox, oy)) = DETAILS_DRAG.get() {
                    if (wp & 1) != 0 && ((x - ox).abs() > sc(5) || (y - oy).abs() > sc(5)) {
                        DETAILS_DRAG.set(None);
                        DETAILS_PENDING_CLICK.set(None);
                        PostMessageW(GetParent(h), WM_UI, 26, 0);
                        return 0;
                    }
                }
                if !TRACK_LIST.replace(true) {
                    let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                    TrackMouseEvent(&mut tme);
                }
                let mut cr: RECT = std::mem::zeroed();
                GetClientRect(h, &mut cr);
                let new_hdr = if !grid_mode && y >= sc(10) && y < hdr_h { details_hdr_col(cr.right, x).map_or(-1, |k| k as i8) } else { -1 };
                let new_row = if y >= hdr_h { hit_item(x, y).map_or(-1, |i| i as isize) } else { -1 };
                let changed = DETAILS_HDR_HOT.replace(new_hdr) != new_hdr || ROWHOT.replace(new_row) != new_row;
                if changed {
                    InvalidateRect(h, ptr::null(), 0);
                }
                return 0;
            }
            WM_MOUSELEAVE => {
                TRACK_LIST.set(false);
                let changed = ROWHOT.replace(-1) != -1 || DETAILS_HDR_HOT.replace(-1) != -1;
                if changed { InvalidateRect(h, ptr::null(), 0); }
                return 0;
            }
            WM_LBUTTONDOWN => {
                SetFocus(h);
                let mut cr: RECT = std::mem::zeroed();
                GetClientRect(h, &mut cr);
                let max_s = details_max_scroll(h);
                if max_s > 0 && x >= cr.right - sc(20) && y >= hdr_h {
                    SetCapture(h);
                    DETAILS_SBAR.set(Some((y, DETAILS_SCROLL.get())));
                    return 0;
                }
                if !grid_mode && y < hdr_h {
                    if y >= sc(10) {
                        if let Some(k) = details_hdr_col(cr.right, x) {
                            PostMessageW(GetParent(h), WM_UI, 24, k as isize);
                        }
                    }
                    return 0;
                }
                let ctrl = GetKeyState(0x11) < 0;
                let shift = GetKeyState(0x10) < 0;
                match hit_item(x, y) {
                    Some(idx) => {
                        if ctrl {
                            DETAILS_SEL.with_borrow_mut(|s| {
                                if !s.remove(&idx) { s.insert(idx); }
                            });
                            DETAILS_FOCUS.set(idx as isize);
                            DETAILS_ANCHOR.set(idx as isize);
                            DETAILS_PENDING_CLICK.set(None);
                        } else if shift && DETAILS_ANCHOR.get() >= 0 {
                            let a = DETAILS_ANCHOR.get() as usize;
                            let (lo, hi) = (a.min(idx), a.max(idx));
                            ST.with_borrow(|st| {
                                DETAILS_SEL.with_borrow_mut(|s| {
                                    s.clear();
                                    for k in lo..=hi {
                                        if st.rows.get(k).is_some_and(|r| !r.hdr) { s.insert(k); }
                                    }
                                });
                            });
                            DETAILS_FOCUS.set(idx as isize);
                            DETAILS_PENDING_CLICK.set(None);
                        } else {
                            let already = DETAILS_SEL.with_borrow(|s| s.contains(&idx));
                            if !already {
                                DETAILS_SEL.with_borrow_mut(|s| { s.clear(); s.insert(idx); });
                                DETAILS_ANCHOR.set(idx as isize);
                                DETAILS_PENDING_CLICK.set(None);
                            } else {
                                DETAILS_PENDING_CLICK.set(Some(idx));
                            }
                            DETAILS_FOCUS.set(idx as isize);
                        }
                        DETAILS_DRAG.set(Some((x, y)));
                    }
                    None => {
                        if !ctrl { DETAILS_SEL.with_borrow_mut(|s| s.clear()); }
                        DETAILS_DRAG.set(None);
                        DETAILS_PENDING_CLICK.set(None);
                    }
                }
                InvalidateRect(h, ptr::null(), 0);
                status_dirty(GetParent(h));
                return 0;
            }
            WM_LBUTTONUP => {
                if DETAILS_SBAR.take().is_some() { ReleaseCapture(); }
                DETAILS_DRAG.set(None);
                if let Some(idx) = DETAILS_PENDING_CLICK.take() {
                    DETAILS_SEL.with_borrow_mut(|s| { s.clear(); s.insert(idx); });
                    DETAILS_FOCUS.set(idx as isize);
                    DETAILS_ANCHOR.set(idx as isize);
                    InvalidateRect(h, ptr::null(), 0);
                    status_dirty(GetParent(h));
                }
                return 0;
            }
            WM_LBUTTONDBLCLK => {
                if y >= hdr_h {
                    if let Some(idx) = hit_item(x, y) {
                        PostMessageW(GetParent(h), WM_UI, 25, idx as isize);
                    }
                }
                return 0;
            }
            WM_RBUTTONDOWN => {
                SetFocus(h);
                if y >= hdr_h {
                    match hit_item(x, y) {
                        Some(idx) => {
                            let has = DETAILS_SEL.with_borrow(|s| s.contains(&idx));
                            if !has {
                                DETAILS_SEL.with_borrow_mut(|s| { s.clear(); s.insert(idx); });
                                DETAILS_FOCUS.set(idx as isize);
                                DETAILS_ANCHOR.set(idx as isize);
                            }
                        }
                        None => { DETAILS_SEL.with_borrow_mut(|s| s.clear()); }
                    }
                    InvalidateRect(h, ptr::null(), 0);
                    status_dirty(GetParent(h));
                }
                return 0;
            }
            WM_RBUTTONUP => {
                if y >= hdr_h {
                    PostMessageW(GetParent(h), WM_UI, 23, 0);
                }
                return 0;
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp >> 16) as u16) as i16 as i32;
                let step_px = if grid_mode { sc(162) } else { sc(ROW_H) * 3 };
                let step = (-delta * step_px) / 120;
                let next = (DETAILS_SCROLL.get() + step).clamp(0, details_max_scroll(h));
                if DETAILS_SCROLL.replace(next) != next {
                    InvalidateRect(h, ptr::null(), 0);
                }
                return 0;
            }
            WM_SIZE => {
                let next = DETAILS_SCROLL.get().clamp(0, details_max_scroll(h));
                DETAILS_SCROLL.set(next);
                InvalidateRect(h, ptr::null(), 0);
                return 0;
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                InvalidateRect(h, ptr::null(), 0);
                return 0;
            }
            WM_KEYDOWN => {
                let vk = wp as u32;
                if matches!(vk, 0x21..=0x28) {
                    let mut cr: RECT = std::mem::zeroed();
                    GetClientRect(h, &mut cr);
                    let gcols = if grid_mode { grid_cols_for(cr.right).0 as isize } else { 1 };
                    let page = if grid_mode { ((cr.bottom - sc(20)) / sc(162)).max(1) as isize * gcols } else { ((cr.bottom - hdr_h) / sc(ROW_H)).max(1) as isize };
                    let cnt = ST.with_borrow(|st| st.rows.len());
                    if cnt == 0 { return 0; }
                    let cur = DETAILS_FOCUS.get();
                    let step = match vk {
                        0x25 => -1,
                        0x27 => 1,
                        0x26 => -gcols,
                        0x28 => gcols,
                        0x21 => -page,
                        0x22 => page,
                        0x24 => -(cnt as isize),
                        _ => cnt as isize,
                    };
                    let mut next = if cur < 0 { 0 } else { (cur + step).clamp(0, cnt as isize - 1) } as usize;
                    let dir_sign = if step < 0 { -1isize } else { 1 };
                    ST.with_borrow(|st| {
                        while st.rows.get(next).is_some_and(|r| r.hdr) {
                            let cand = next as isize + dir_sign;
                            if cand < 0 || cand >= cnt as isize { break; }
                            next = cand as usize;
                        }
                    });
                    let shift = GetKeyState(0x10) < 0;
                    if shift {
                        let a = if DETAILS_ANCHOR.get() >= 0 { DETAILS_ANCHOR.get() as usize } else { next };
                        DETAILS_ANCHOR.set(a as isize);
                        let (lo, hi) = (a.min(next), a.max(next));
                        ST.with_borrow(|st| {
                            DETAILS_SEL.with_borrow_mut(|s| {
                                s.clear();
                                for k in lo..=hi {
                                    if st.rows.get(k).is_some_and(|r| !r.hdr) { s.insert(k); }
                                }
                            });
                        });
                    } else {
                        DETAILS_SEL.with_borrow_mut(|s| { s.clear(); s.insert(next); });
                        DETAILS_ANCHOR.set(next as isize);
                    }
                    DETAILS_FOCUS.set(next as isize);
                    details_ensure_visible(h, next);
                    InvalidateRect(h, ptr::null(), 0);
                    status_dirty(GetParent(h));
                    return 0;
                }
                if vk == 0x0D {
                    let f = DETAILS_FOCUS.get();
                    if f >= 0 { PostMessageW(GetParent(h), WM_UI, 25, f); }
                    return 0;
                }
                PostMessageW(GetParent(h), WM_UI, 27, wp as isize);
                return 0;
            }
            WM_CHAR => {
                if wp >= 0x20 && GetKeyState(0x11) >= 0 {
                    if let Some(ch) = char::from_u32(wp as u32).and_then(|c| c.to_lowercase().next()) {
                        let start = (DETAILS_FOCUS.get().max(-1) + 1) as usize;
                        let hit = ST.with_borrow(|st| {
                            let len = st.rows.len();
                            (0..len).map(|k| (start + k) % len).find(|&i| {
                                !st.rows[i].hdr && st.rows[i].name.chars().next().and_then(|c| c.to_lowercase().next()) == Some(ch)
                            })
                        });
                        if let Some(idx) = hit {
                            details_select_only(h, idx);
                            status_dirty(GetParent(h));
                        }
                    }
                }
                return 0;
            }
            _ => return DefSubclassProc(h, m, wp, lp),
        }
    }
    DefSubclassProc(h, m, wp, lp)
}

struct Layout { tabs: Vec<RECT>, close: Vec<RECT>, plus: RECT, glass_btn: RECT, cap_min: RECT, cap_max: RECT, cap_close: RECT, back: RECT, fwd: RECT, up: RECT, reload: RECT, pill: RECT, search: RECT, new_btn: RECT, cmds: Vec<RECT>, sort_btn: RECT, view: RECT, more_btn: RECT }

pub(crate) fn rc(l: i32, t: i32, r: i32, b: i32) -> RECT { RECT { left: l, top: t, right: r, bottom: b } }

fn layout(cw: i32, n: usize) -> Layout {
    let cap_w = sc(32);
    let cap_gap = sc(4);
    let cap_close = rc(cw - sc(12) - cap_w, sc(8), cw - sc(12), sc(34));
    let cap_max = rc(cap_close.left - cap_gap - cap_w, sc(8), cap_close.left - cap_gap, sc(34));
    let cap_min = rc(cap_max.left - cap_gap - cap_w, sc(8), cap_max.left - cap_gap, sc(34));
    let glass_btn = rc(cap_min.left - sc(8) - cap_w, sc(8), cap_min.left - sc(8), sc(34));

    let (ty0, ty1) = (sc(6), sc(36));
    let tab_x0 = sc(16);
    let avail_tabs = (glass_btn.left - tab_x0 - sc(38)).max(sc(90));
    let tw = (avail_tabs / n.max(1) as i32 - sc(5)).clamp(sc(72), sc(200));
    let tabs: Vec<RECT> = (0..n as i32).map(|i| { let l = tab_x0 + i * (tw + sc(5)); rc(l, ty0, l + tw, ty1) }).collect();
    let close = tabs.iter().map(|t| rc(t.right - sc(26), (t.top + t.bottom) / 2 - sc(9), t.right - sc(8), (t.top + t.bottom) / 2 + sc(9))).collect();
    let px = tabs.last().map_or(tab_x0, |t| t.right + sc(5));
    let plus = rc(px, ty0 + sc(2), px + sc(26), ty1 - sc(2));

    let (ny0, ny1, bs) = (sc(46), sc(78), sc(28));
    let nav_btn = |i: i32| rc(sc(16) + i * (bs + sc(2)), ny0 + sc(2), sc(16) + i * (bs + sc(2)) + bs, ny1 - sc(2));
    let up = nav_btn(2);
    let nav_right = up.right + sc(4);

    let cbw = sc(30);
    let wide_cmd = cw >= sc(860);
    let vw_btn = if wide_cmd { sc(74) } else { cbw };
    let sw_btn = if wide_cmd { sc(66) } else { cbw };
    let nw_btn = if cw >= sc(680) { sc(72) } else { cbw };
    let more_btn = rc(cw - sc(12) - cbw, ny0, cw - sc(12), ny1);
    let view = rc(more_btn.left - sc(5) - vw_btn, ny0, more_btn.left - sc(5), ny1);
    let sort_btn = rc(view.left - sc(5) - sw_btn, ny0, view.left - sc(5), ny1);
    let new_btn = rc(sort_btn.left - sc(6) - nw_btn, ny0, sort_btn.left - sc(6), ny1);

    let search_w = if cw >= sc(980) { sc(144) } else { sc(32) };
    let search = rc(new_btn.left - sc(6) - search_w, ny0, new_btn.left - sc(6), ny1);
    let pill = rc(nav_right + sc(8), ny0, (search.left - sc(8)).max(nav_right + sc(60)), ny1);

    Layout { tabs, close, plus, glass_btn, cap_min, cap_max, cap_close, back: nav_btn(0), fwd: nav_btn(1), up, reload: rc(0, 0, 0, 0), pill, search, new_btn, cmds: Vec::new(), sort_btn, view, more_btn }
}

fn inside(r: &RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }

fn hit(l: &Layout, x: i32, y: i32) -> i32 {
    for (k, r) in [(WIN_CLOSE, &l.cap_close), (WIN_MAX, &l.cap_max), (WIN_MIN, &l.cap_min), (GLASS_BTN, &l.glass_btn)] {
        if inside(r, x, y) { return k; }
    }
    for (i, c) in l.close.iter().enumerate() { if inside(c, x, y) && l.tabs.len() > 1 { return CLOSE + i as i32; } }
    for (i, t) in l.tabs.iter().enumerate() { if inside(t, x, y) { return TAB + i as i32; } }
    for (k, r) in [(BACK, &l.back), (FWD, &l.fwd), (UP, &l.up), (RELOAD, &l.reload), (SEARCH, &l.search), (NEW_BTN, &l.new_btn), (SORT_BTN, &l.sort_btn), (VIEW, &l.view), (MORE_BTN, &l.more_btn), (PLUS, &l.plus)] {
        if inside(r, x, y) { return k; }
    }
    for (i, r) in l.cmds.iter().enumerate() { if inside(r, x, y) { return CMD + i as i32; } }
    NONE
}

pub fn place_edit(chrome: HWND) {
    unsafe {
        let edit = ST.with(|c| c.try_borrow().map_or(ptr::null_mut(), |s| s.edit));
        if edit.is_null() { return; }
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(chrome, &mut r);
        let p = layout(r.right, 1).pill;
        let eh = sc(20);
        MoveWindow(edit, p.left + sc(40), (p.top + p.bottom - eh) / 2, (p.right - p.left - sc(40) - sc(16)).max(0), eh, 1);
        if GetFocus() != edit { ShowWindow(edit, SW_HIDE); }
    }
}

pub fn gdiplus_start() {
    use windows_sys::Win32::Graphics::GdiPlus::{GdiplusStartup, GdiplusStartupInput};
    unsafe {
        let (mut tok, mut inp): (usize, GdiplusStartupInput) = (0, std::mem::zeroed());
        inp.GdiplusVersion = 1;
        GdiplusStartup(&mut tok, &inp, ptr::null_mut());
    }
}

thread_local! {
    static GDIP_BRUSHES: RefCell<HashMap<u32, isize>> = RefCell::new(HashMap::new());
}

unsafe fn cached_gdip_brush(argb: u32) -> *mut windows_sys::Win32::Graphics::GdiPlus::GpSolidFill {
    use windows_sys::Win32::Graphics::GdiPlus::{GdipCreateSolidFill, GdipDeleteBrush, GpBrush, GpSolidFill};
    GDIP_BRUSHES.with_borrow_mut(|m| {
        if let Some(&b) = m.get(&argb) {
            return b as *mut GpSolidFill;
        }
        if m.len() >= 64 {
            for &b in m.values() {
                GdipDeleteBrush(b as *mut GpBrush);
            }
            m.clear();
        }
        let mut br: *mut GpSolidFill = ptr::null_mut();
        GdipCreateSolidFill(argb, &mut br);
        if !br.is_null() {
            m.insert(argb, br as isize);
        }
        br
    })
}

unsafe fn round_path_rect(r: RECT, rad: f32) -> *mut GpPath {
    let (w, h) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    if w <= 0.0 || h <= 0.0 { return ptr::null_mut(); }
    let mut path: *mut GpPath = ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
        return ptr::null_mut();
    }
    let (x, y) = (r.left as f32, r.top as f32);
    let d = (rad * 2.0).min(w).min(h).max(0.5);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    path
}

pub(crate) unsafe fn fill(dc: HDC, r: RECT, c: u32, rad: i32) {
    fill_alpha(dc, r, c, rad, 255);
}

pub(crate) unsafe fn fill_alpha(dc: HDC, r: RECT, c: u32, rad: i32, alpha: u8) {
    let rad = if winrust_common::style::style().square() { 0 } else { rad };
    let (wd, ht) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
    if wd <= 0.0 || ht <= 0.0 { return; }
    let fg = EX_G.get();
    let owned = fg.is_null();
    if owned && rad <= 0 && alpha == 255 {
        SetDCBrushColor(dc, c);
        FillRect(dc, &r, GetStockObject(DC_BRUSH as i32) as HBRUSH);
        return;
    }
    let g = if !owned {
        fg
    } else {
        let mut gp: *mut GpGraphics = ptr::null_mut();
        if GdipCreateFromHDC(dc, &mut gp) != 0 || gp.is_null() {
            SetDCBrushColor(dc, c);
            let b = GetStockObject(DC_BRUSH as i32) as HBRUSH;
            let (ob, op) = (SelectObject(dc, b as HGDIOBJ), SelectObject(dc, GetStockObject(NULL_PEN)));
            RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, rad, rad);
            SelectObject(dc, ob);
            SelectObject(dc, op);
            return;
        }
        GdipSetSmoothingMode(gp, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(gp, PixelOffsetModeHalf);
        gp
    };
    let argb = argb_col(c, alpha);
    let br = cached_gdip_brush(argb);
    if !br.is_null() {
        if rad <= 0 {
            GdipFillRectangle(g, br as *mut GpBrush, r.left as f32, r.top as f32, wd, ht);
        } else {
            thread_local! {
                static GDIP_PATH: Cell<isize> = const { Cell::new(0) };
            }
            let (x, y, d) = (r.left as f32, r.top as f32, (rad as f32).min(wd).min(ht));
            let mut path = GDIP_PATH.get() as *mut GpPath;
            if path.is_null() {
                GdipCreatePath(FillModeAlternate, &mut path);
                GDIP_PATH.set(path as isize);
            } else {
                GdipResetPath(path);
            }
            if !path.is_null() {
                GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
                GdipAddPathArc(path, x + wd - d, y, d, d, 270.0, 90.0);
                GdipAddPathArc(path, x + wd - d, y + ht - d, d, d, 0.0, 90.0);
                GdipAddPathArc(path, x, y + ht - d, d, d, 90.0, 90.0);
                GdipClosePathFigure(path);
                GdipFillPath(g, br as *mut GpBrush, path);
            }
        }
    }
    if owned {
        GdipDeleteGraphics(g);
    }
}

unsafe fn stroke_round(dc: HDC, r: RECT, c: u32, rad: i32, alpha: u8, width: f32) {
    let rad = if winrust_common::style::style().square() { 0 } else { rad };
    let (wd, ht) = ((r.right - r.left) as f32 - width, (r.bottom - r.top) as f32 - width);
    if wd <= 1.0 || ht <= 1.0 { return; }
    let fg = EX_G.get();
    let owned = fg.is_null();
    let g = if !owned {
        fg
    } else {
        let mut gp: *mut GpGraphics = ptr::null_mut();
        if GdipCreateFromHDC(dc, &mut gp) != 0 || gp.is_null() { return; }
        GdipSetSmoothingMode(gp, SmoothingModeAntiAlias);
        GdipSetPixelOffsetMode(gp, PixelOffsetModeHalf);
        gp
    };
    let mut pen: *mut GpPen = ptr::null_mut();
    if GdipCreatePen1(argb_col(c, alpha), width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
        let half = width * 0.5;
        let mut p2: *mut GpPath = ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut p2) == 0 && !p2.is_null() {
            let (x, y) = (r.left as f32 + half, r.top as f32 + half);
            let d = (rad as f32 - width).min(wd).min(ht).max(1.0);
            GdipAddPathArc(p2, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(p2, x + wd - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(p2, x + wd - d, y + ht - d, d, d, 0.0, 90.0);
            GdipAddPathArc(p2, x, y + ht - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(p2);
            GdipDrawPath(g, pen, p2);
            GdipDeletePath(p2);
        }
        GdipDeletePen(pen);
    }
    if owned {
        GdipDeleteGraphics(g);
    }
}

unsafe fn draw_glass_panel(dc: HDC, r: RECT, rad: i32, base_col: u32, glass: u8, accented: bool) {
    let rad = if winrust_common::style::style().square() { 0 } else { rad };
    let light = winrust_common::style::style().light();
    let (a_top, a_bot, spec_a, rim_a) = match glass {
        0 => (255u8, 255u8, 0u8, if light { 200u8 } else { 55u8 }),
        1 => (96, 82, if light { 40 } else { 18 }, if light { 110 } else { 36 }),
        2 => (58, 46, if light { 35 } else { 14 }, if light { 95 } else { 32 }),
        3 => (52, 38, if light { 52 } else { 24 }, if light { 125 } else { 52 }),
        _ => (94, 62, if light { 110 } else { 48 }, if light { 150 } else { 64 }),
    };
    let fg = EX_G.get();
    if glass == 4 {
        let tint_c = mix(base_col, rgb(255, 255, 255), if light { 0.14 } else { 0.03 });
        let tint_a = if light { 165u8 } else { 148u8 };
        let _ = fg;
        fill_alpha(dc, r, tint_c, rad, tint_a);
    } else {
        fill_alpha(dc, r, base_col, rad, a_top);
    }
    let _ = (accented, light, rim_a, a_bot, spec_a);
}

fn premul_bgra(px: &mut [u32], has_alpha: bool) {
    if !has_alpha {
        if px.iter().any(|&p| (p & 0x00FF_FFFF) != 0) {
            for p in px.iter_mut() { *p |= 0xFF00_0000; }
        }
        return;
    }
    let straight = px.iter().any(|&p| {
        let a = p >> 24;
        ((p >> 16) & 255) > a || ((p >> 8) & 255) > a || (p & 255) > a
    });
    if straight {
        for p in px.iter_mut() {
            let a = *p >> 24;
            if a == 0 { *p = 0; }
            else if a < 255 {
                let r = (((*p >> 16) & 255) * a + 127) / 255;
                let g = (((*p >> 8) & 255) * a + 127) / 255;
                let b = ((*p & 255) * a + 127) / 255;
                *p = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }
}

pub unsafe fn register_thumb_bmp(hbmp: HBITMAP) -> i32 {
    if hbmp.is_null() { return -1; }
    let mut bm: BITMAP = std::mem::zeroed();
    if GetObjectW(hbmp, size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut _) == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return -1;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..std::mem::zeroed()
    };
    let mut px = vec![0u32; (w * h) as usize].into_boxed_slice();
    let dc = GetDC(ptr::null_mut());
    let ok = GetDIBits(dc, hbmp, 0, h as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS) != 0;
    ReleaseDC(ptr::null_mut(), dc);
    if !ok { return -1; }
    let has_alpha = px.iter().any(|&p| (p >> 24) != 0);
    premul_bgra(&mut px, has_alpha);
    let mut gp_bmp: *mut GpBitmap = ptr::null_mut();
    if GdipCreateBitmapFromScan0(w, h, w * 4, 0x000E_200B, px.as_ptr() as *const u8, &mut gp_bmp) != 0 || gp_bmp.is_null() {
        return -1;
    }
    THUMB_DATA.with_borrow_mut(|v| {
        v.push(PinnedBmp { _px: px, w, h, gp: gp_bmp as isize });
        (v.len() - 1) as i32
    })
}

pub fn clear_thumb_cache() {
    THUMB_DATA.with_borrow_mut(|v| v.clear());
    HIML_GP_CACHE.with_borrow_mut(|m| m.clear());
}

unsafe fn draw_gp_cut_scaled(fg: *mut GpGraphics, img: *mut GpImage, iw: i32, ih: i32, x: i32, y: i32, w: i32, h: i32, cut: bool, src_px: Option<&[u32]>) {
    if !cut {
        GdipDrawImageRectI(fg, img, x, y, w, h);
        return;
    }
    if let Some(spx) = src_px {
        thread_local! {
            static CUT_PX: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        }
        CUT_PX.with_borrow_mut(|buf| {
            buf.resize(spx.len(), 0);
            for (d, &p) in buf.iter_mut().zip(spx.iter()) {
                let (a, r, g, b) = ((p >> 24) & 255, (p >> 16) & 255, (p >> 8) & 255, p & 255);
                *d = (((a * 45) / 100) << 24) | (((r * 45) / 100) << 16) | (((g * 45) / 100) << 8) | ((b * 45) / 100);
            }
            let mut tmp: *mut GpBitmap = ptr::null_mut();
            if GdipCreateBitmapFromScan0(iw, ih, iw * 4, 0x000E_200B, buf.as_ptr() as *const u8, &mut tmp) == 0 && !tmp.is_null() {
                GdipDrawImageRectI(fg, tmp as *mut GpImage, x, y, w, h);
                GdipDisposeImage(tmp as *mut GpImage);
            }
        });
    } else {
        GdipDrawImageRectI(fg, img, x, y, w, h);
    }
}

unsafe fn draw_thumb_alpha(idx: i32, dst: RECT, rad: i32, cut: bool) -> bool {
    let fg = EX_G.get();
    if fg.is_null() || idx < 0 { return false; }
    THUMB_DATA.with_borrow(|v| {
        let Some(t) = v.get(idx as usize) else { return false };
        if t.gp == 0 || t.w <= 0 || t.h <= 0 { return false; }
        let (dw, dh) = ((dst.right - dst.left).max(1) as f32, (dst.bottom - dst.top).max(1) as f32);
        let scale = (dw / t.w as f32).min(dh / t.h as f32);
        let (rw, rh) = (((t.w as f32 * scale).round() as i32).max(1), ((t.h as f32 * scale).round() as i32).max(1));
        let rx = dst.left + (dst.right - dst.left - rw) / 2;
        let ry = dst.top + (dst.bottom - dst.top - rh) / 2;
        let clip_r = rc(rx, ry, rx + rw, ry + rh);
        let p = round_path_rect(clip_r, (rad as f32 * 0.5).max(1.0));
        if !p.is_null() {
            GdipSetClipPath(fg, p, CombineModeReplace);
        }
        draw_gp_cut_scaled(fg, t.gp as *mut GpImage, t.w, t.h, rx, ry, rw, rh, cut, Some(&t._px));
        if !p.is_null() {
            GdipResetClip(fg);
            GdipDeletePath(p);
        }
        true
    })
}

unsafe fn draw_himl_alpha(dc: HDC, himl: *mut core::ffi::c_void, idx: i32, x: i32, y: i32, w: i32, h: i32, cut: bool) {
    let fg = EX_G.get();
    if fg.is_null() || himl.is_null() || idx < 0 {
        ImageList_Draw(himl as _, idx, dc, x, y, ILD_TRANSPARENT);
        return;
    }
    let key = (himl as usize, idx, w.max(h));
    HIML_GP_CACHE.with_borrow_mut(|m| {
        if !m.contains_key(&key) {
            let (sz_w, sz_h) = (w.max(1), h.max(1));
            let mut pb = vec![0u32; (sz_w * sz_h) as usize].into_boxed_slice();
            let mut got_32 = false;
            let ic = ImageList_GetIcon(himl as _, idx, ILD_TRANSPARENT);
            if !ic.is_null() {
                let mut ii: ICONINFO = std::mem::zeroed();
                if windows_sys::Win32::UI::WindowsAndMessaging::GetIconInfo(ic, &mut ii) != 0 {
                    if !ii.hbmColor.is_null() {
                        let mut bm: BITMAP = std::mem::zeroed();
                        if GetObjectW(ii.hbmColor, size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut _) != 0 && bm.bmBitsPixel == 32 && bm.bmWidth == sz_w && bm.bmHeight == sz_h {
                            let mut bi: BITMAPINFO = std::mem::zeroed();
                            bi.bmiHeader = BITMAPINFOHEADER {
                                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: sz_w,
                                biHeight: -sz_h,
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB,
                                ..std::mem::zeroed()
                            };
                            if GetDIBits(dc, ii.hbmColor, 0, sz_h as u32, pb.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS) != 0 && pb.iter().any(|&p| (p >> 24) != 0) {
                                premul_bgra(&mut pb, true);
                                got_32 = true;
                            }
                        }
                        DeleteObject(ii.hbmColor);
                    }
                    if !ii.hbmMask.is_null() { DeleteObject(ii.hbmMask); }
                }
                windows_sys::Win32::UI::WindowsAndMessaging::DestroyIcon(ic);
            }
            if !got_32 {
                let mem = CreateCompatibleDC(dc);
                let (bmp_b, bits_b) = create_dib32(dc, sz_w, sz_h);
                let (bmp_w, bits_w) = create_dib32(dc, sz_w, sz_h);
                if !mem.is_null() && !bmp_b.is_null() && !bmp_w.is_null() && !bits_b.is_null() && !bits_w.is_null() {
                    let old = SelectObject(mem, bmp_b as HGDIOBJ);
                    std::slice::from_raw_parts_mut(bits_b as *mut u32, (sz_w * sz_h) as usize).fill(0x0000_0000);
                    ImageList_Draw(himl as _, idx, mem, 0, 0, ILD_TRANSPARENT);
                    GdiFlush();
                    SelectObject(mem, bmp_w as HGDIOBJ);
                    std::slice::from_raw_parts_mut(bits_w as *mut u32, (sz_w * sz_h) as usize).fill(0x00FF_FFFF);
                    ImageList_Draw(himl as _, idx, mem, 0, 0, ILD_TRANSPARENT);
                    GdiFlush();
                    let bs = std::slice::from_raw_parts(bits_b as *const u32, (sz_w * sz_h) as usize);
                    let ws = std::slice::from_raw_parts(bits_w as *const u32, (sz_w * sz_h) as usize);
                    for i in 0..pb.len() {
                        let (b0, w0) = (bs[i], ws[i]);
                        let (br, bg_, bb) = ((b0 >> 16) & 255, (b0 >> 8) & 255, b0 & 255);
                        let (wr, wg, wb) = ((w0 >> 16) & 255, (w0 >> 8) & 255, w0 & 255);
                        let a = 255i32 - (((wr as i32 - br as i32) + (wg as i32 - bg_ as i32) + (wb as i32 - bb as i32)) / 3).clamp(0, 255);
                        pb[i] = ((a as u32) << 24) | (br.min(a as u32) << 16) | (bg_.min(a as u32) << 8) | bb.min(a as u32);
                    }
                    SelectObject(mem, old);
                }
                if !bmp_b.is_null() { DeleteObject(bmp_b as HGDIOBJ); }
                if !bmp_w.is_null() { DeleteObject(bmp_w as HGDIOBJ); }
                if !mem.is_null() { DeleteDC(mem); }
            }
            let mut gp: *mut GpBitmap = ptr::null_mut();
            if GdipCreateBitmapFromScan0(sz_w, sz_h, sz_w * 4, 0x000E_200B, pb.as_ptr() as *const u8, &mut gp) == 0 && !gp.is_null() {
                if m.len() >= 256 { m.clear(); }
                m.insert(key, PinnedBmp { _px: pb, w: sz_w, h: sz_h, gp: gp as isize });
            }
        }
        if let Some(entry) = m.get(&key) {
            draw_gp_cut_scaled(fg, entry.gp as *mut GpImage, entry.w, entry.h, x, y, w, h, cut, Some(&entry._px));
        }
    });
}

unsafe fn draw_text_flags(dc: HDC, s: &str, mut r: RECT, c: u32, dt_flags: u32) {
    if s.is_empty() { return; }
    let (dst_bits, dst_w, dst_h) = EX_BITS.get();
    if !dst_bits.is_null() {
        let (rw, rh) = ((r.right - r.left).max(0), (r.bottom - r.top).max(0));
        if rw == 0 || rh == 0 { return; }
        thread_local! {
            static TEXT_BUF: Cell<(HDC, HBITMAP, *mut core::ffi::c_void, i32, i32)> = const { Cell::new((ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0, 0)) };
        }
        let (mut mem, mut bmp, mut src_bits, bw, bh) = TEXT_BUF.get();
        if mem.is_null() { mem = CreateCompatibleDC(dc); }
        if bmp.is_null() || rw > bw || rh > bh {
            let nw = rw.max(bw).max(64);
            let nh = rh.max(bh).max(32);
            let (nb, nb_bits) = create_dib32(dc, nw, nh);
            let prev = SelectObject(mem, nb as HGDIOBJ);
            if !bmp.is_null() { DeleteObject(prev); }
            bmp = nb;
            src_bits = nb_bits;
            TEXT_BUF.set((mem, bmp, src_bits, nw, nh));
        }
        let stride = TEXT_BUF.get().3;
        if !bmp.is_null() && !src_bits.is_null() {
            let src_mut = std::slice::from_raw_parts_mut(src_bits as *mut u32, (stride * rh) as usize);
            if rw == stride { src_mut.fill(0); } else {
                for yy in 0..rh as usize {
                    let row_off = yy * stride as usize;
                    src_mut[row_off..row_off + rw as usize].fill(0);
                }
            }
            let f = GetCurrentObject(dc, OBJ_FONT as u32);
            let of = SelectObject(mem, f);
            SetBkMode(mem, TRANSPARENT as i32);
            SetTextColor(mem, 0x00FF_FFFF);
            let mut lr = RECT { left: 0, top: 0, right: rw, bottom: rh };
            WBUF.with_borrow_mut(|b| {
                b.clear();
                b.extend(s.encode_utf16());
                DrawTextW(mem, b.as_ptr(), b.len() as i32, &mut lr, dt_flags);
            });
            GdiFlush();
            let (cr, cg, cb) = ((c & 255), ((c >> 8) & 255), ((c >> 16) & 255));
            let opaque_px = (255u32 << 24) | (cr << 16) | (cg << 8) | cb;
            let src = std::slice::from_raw_parts(src_bits as *const u32, (stride * rh) as usize);
            let dst = std::slice::from_raw_parts_mut(dst_bits, (dst_w * dst_h) as usize);
            for yy in 0..rh {
                let dy = r.top + yy;
                if dy < 0 || dy >= dst_h { continue; }
                let row_src = (yy * stride) as usize;
                let row_dst = (dy * dst_w) as usize;
                for xx in 0..rw {
                    let p = src[row_src + xx as usize];
                    if p == 0 { continue; }
                    let dx = r.left + xx;
                    if dx < 0 || dx >= dst_w { continue; }
                    let a = (((p & 255) * 29 + ((p >> 8) & 255) * 150 + ((p >> 16) & 255) * 77) >> 8).min(255);
                    if a == 0 { continue; }
                    if a == 255 { dst[row_dst + dx as usize] = opaque_px; continue; }
                    let inv = 255 - a;
                    let dp = dst[row_dst + dx as usize];
                    let (da, dr, dg, db) = ((dp >> 24) & 255, (dp >> 16) & 255, (dp >> 8) & 255, dp & 255);
                    dst[row_dst + dx as usize] = ((a + (da * inv + 127) / 255) << 24)
                        | (((cr * a + dr * inv + 127) / 255) << 16)
                        | (((cg * a + dg * inv + 127) / 255) << 8)
                        | ((cb * a + db * inv + 127) / 255);
                }
            }
            SelectObject(mem, of);
        }
        return;
    }
    SetTextColor(dc, c);
    WBUF.with_borrow_mut(|b| {
        b.clear();
        b.extend(s.encode_utf16());
        DrawTextW(dc, b.as_ptr(), b.len() as i32, &mut r, dt_flags);
    });
}

pub(crate) unsafe fn text(dc: HDC, s: &str, r: RECT, c: u32, flags: u32) {
    draw_text_flags(dc, s, r, c, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
}

unsafe fn text_wrap(dc: HDC, s: &str, r: RECT, c: u32) {
    draw_text_flags(dc, s, r, c, DT_CENTER | DT_WORDBREAK | DT_NOPREFIX | DT_END_ELLIPSIS);
}

unsafe fn glow(dc: HDC, key: i32, r: RECT, base: u32, to: u32, rad: i32, on: bool) {
    let (t, p) = (hv(key, on), press_t(key));
    if t > 0.01 || p > 0.0 {
        let a = if ex_glass() == 0 { 255 } else { (110.0 + 115.0 * t.max(p)).round() as u8 };
        fill_alpha(dc, r, mix(mix(base, to, t), pal().accent, 0.45 * p), rad, a);
    }
}

unsafe fn paint_drop_btn(dc: HDC, key: i32, r: RECT, cb: u32, hot: i32, glyph: &str, glyph_col: u32, label: &str, f_glyph: HFONT, f_txt: HFONT, f_small: HFONT) {
    let glass = ex_glass();
    if hot == key {
        glow(dc, key, r, cb, pal().hover, sc(9), true);
    } else if r.right - r.left > sc(48) {
        fill_alpha(dc, r, mix(pal().bg, pal().text, 0.055), sc(9), if glass == 0 { 255 } else { 115 });
    }
    if r.right - r.left > sc(48) {
        SelectObject(dc, f_glyph);
        text(dc, glyph, rc(r.left + sc(5), r.top, r.left + sc(25), r.bottom), glyph_col, DT_CENTER);
        SelectObject(dc, f_txt);
        text(dc, label, rc(r.left + sc(26), r.top, r.right - sc(16), r.bottom), pal().text, DT_LEFT);
        SelectObject(dc, f_small);
        text(dc, "\u{E70D}", rc(r.right - sc(16), r.top, r.right - sc(3), r.bottom), pal().dim, DT_CENTER);
    } else {
        SelectObject(dc, f_glyph);
        text(dc, glyph, r, glyph_col, DT_CENTER);
    }
}

unsafe fn paint_chrome(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(hwnd, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut cr);
    let snap = ST.with(|c| c.try_borrow().ok().map(|s| (s.tabs.iter().map(label).collect::<Vec<_>>(), s.active, s.hist.pos > 0, s.hist.pos + 1 < s.hist.v.len(), s.thumbs, s.edit, s.dir.clone())));
    let Some((labels, active, can_back, can_fwd, thumbs, edit, dir)) = snap else { EndPaint(hwnd, &ps); return };
    BUSY.set(false);
    let glass = ex_glass();
    let clear_px = if glass == 0 { argb_col(pal().bg, 255) } else { 0 };
    let dc = CHROME_BUF.with_borrow_mut(|b| b.begin(wdc, cr.right, cr.bottom, clear_px));
    if glass == 0 {
        winrust_common::style::backdrop(dc, cr, sc(100) as f32 / 100.0);
    }
    let header_card = rc(sc(10), sc(3), cr.right - sc(10), cr.bottom - sc(3));
    draw_glass_panel(dc, header_card, sc(16), pal().bg, glass, false);
    SetBkMode(dc, TRANSPARENT as i32);
    let l = layout(cr.right, labels.len());
    let hot = HOT.get();
    let mut cf = CHROME_FONTS.get();
    if cf[0] == 0 {
        cf = [font(13, 400, ui_face()), font(15, 400, winrust_common::style::icon_face()), font(12, 400, winrust_common::style::icon_face())];
        CHROME_FONTS.set(cf);
    }
    let [f_txt, f_glyph, f_small] = [cf[0] as HFONT, cf[1] as HFONT, cf[2] as HFONT];
    let of = SelectObject(dc, f_txt);

    let tb = toolbar_bg();
    for (i, t) in l.tabs.iter().enumerate() {
        let on = i == active;
        let (th, ta) = (hv(TAB + i as i32, hot == TAB + i as i32 || hot == CLOSE + i as i32), hv(1000 + i as i32, on));
        let p = press_t(TAB + i as i32);
        let tab_col = if on { mix(tb, pal().accent, 0.14) } else { mix(mix(pal().bg, pal().text, 0.06 * th), pal().accent, 0.22 * p) };
        if on || th > 0.01 || p > 0.0 {
            let ta_u = if glass == 0 { 255 } else if on { 188 } else { (65.0 + 95.0 * th.max(p)).round() as u8 };
            fill_alpha(dc, *t, tab_col, sc(11), ta_u);
            if on {
                fill(dc, rc(t.left + sc(12), t.bottom - sc(3), t.right - sc(12), t.bottom - sc(1)), pal().accent, sc(2));
            }
        }
        SelectObject(dc, f_small);
        text(dc, "\u{E8B7}", rc(t.left + sc(10), t.top, t.left + sc(26), t.bottom), if on { pal().accent } else { 0x001E_B7F7 }, DT_CENTER);
        SelectObject(dc, f_txt);
        text(dc, &labels[i], rc(t.left + sc(29), t.top, t.right - sc(if labels.len() > 1 { 30 } else { 10 }), t.bottom), mix(pal().dim, pal().text, ta.max(th).max(0.35)), DT_LEFT);
        if labels.len() > 1 && (on || th > 0.05) {
            let c = l.close[i];
            glow(dc, CLOSE + i as i32, c, tab_col, pal().hover, sc(7), hot == CLOSE + i as i32);
            SelectObject(dc, f_small);
            text(dc, "\u{E711}", c, mix(pal().dim, pal().text, if hot == CLOSE + i as i32 { 1.0 } else { 0.5 }), DT_CENTER);
        }
    }
    fill_alpha(dc, l.plus, mix(pal().bg, pal().text, if hot == PLUS { 0.14 } else { 0.05 }), sc(9), if glass == 0 { 255 } else { 120 });
    SelectObject(dc, f_small);
    text(dc, "\u{E710}", l.plus, pal().text, DT_CENTER);

    let g_hot = hot == GLASS_BTN;
    fill_alpha(dc, l.glass_btn, mix(pal().bg, pal().text, if g_hot { 0.16 } else { 0.05 }), sc(9), if glass == 0 { 255 } else { 125 });
    SelectObject(dc, f_small);
    text(dc, "\u{E790}", l.glass_btn, pal().accent, DT_CENTER);

    for (k, r, g, red) in [(WIN_MIN, l.cap_min, "\u{E921}", false), (WIN_MAX, l.cap_max, if IsZoomed(GetParent(hwnd)) != 0 { "\u{E923}" } else { "\u{E922}" }, false), (WIN_CLOSE, l.cap_close, "\u{E8BB}", true)] {
        let on_h = hot == k;
        fill_alpha(dc, r, if red && on_h { 0x0023_11E8 } else { mix(pal().bg, pal().text, if on_h { 0.16 } else { 0.05 }) }, sc(9), if glass == 0 || (red && on_h) { 255 } else { 125 });
        SelectObject(dc, f_small);
        text(dc, g, r, if red && on_h { 0x00FF_FFFF } else { pal().text }, DT_CENTER);
    }

    SelectObject(dc, f_glyph);
    for (k, r, g, enabled) in [(BACK, l.back, "\u{E72B}", can_back), (FWD, l.fwd, "\u{E72A}", can_fwd), (UP, l.up, "\u{E74A}", true)] {
        if enabled { glow(dc, k, r, tb, pal().hover, sc(8), hot == k); }
        text(dc, g, r, if enabled { pal().text } else { off() }, DT_CENTER);
    }

    let s_hov = hv(SEARCH, hot == SEARCH);
    fill_alpha(dc, l.search, mix(pill(), pal().hover, s_hov * 0.5), sc(12), if glass == 0 { 255 } else { 130 });
    if l.search.right - l.search.left > sc(80) {
        SelectObject(dc, f_txt);
        let cur_name = label(&dir);
        let stxt = format!("Search {}", cur_name);
        text(dc, &stxt, rc(l.search.left + sc(12), l.search.top, l.search.right - sc(28), l.search.bottom), pal().dim, DT_LEFT);
        SelectObject(dc, f_small);
        text(dc, "\u{E721}", rc(l.search.right - sc(28), l.search.top, l.search.right - sc(4), l.search.bottom), pal().accent, DT_CENTER);
    } else {
        SelectObject(dc, f_glyph);
        text(dc, "\u{E721}", l.search, pal().text, DT_CENTER);
    }

    fill_alpha(dc, l.new_btn, mix(pal().bg, pal().accent, if hot == NEW_BTN { 0.30 } else { 0.18 }), sc(11), if glass == 0 { 255 } else { 175 });
    if l.new_btn.right - l.new_btn.left > sc(48) {
        SelectObject(dc, f_small);
        text(dc, "\u{E710}", rc(l.new_btn.left + sc(6), l.new_btn.top, l.new_btn.left + sc(22), l.new_btn.bottom), pal().accent, DT_CENTER);
        SelectObject(dc, f_txt);
        text(dc, "New", rc(l.new_btn.left + sc(22), l.new_btn.top, l.new_btn.right - sc(16), l.new_btn.bottom), pal().text, DT_LEFT);
        SelectObject(dc, f_small);
        text(dc, "\u{E70D}", rc(l.new_btn.right - sc(16), l.new_btn.top, l.new_btn.right - sc(3), l.new_btn.bottom), pal().dim, DT_CENTER);
    } else {
        SelectObject(dc, f_small);
        text(dc, "\u{E710}", l.new_btn, pal().accent, DT_CENTER);
    }

    let cb = cmd_bg();
    if !l.cmds.is_empty() {
        SelectObject(dc, f_small);
        for (i, r) in l.cmds.iter().enumerate() {
            glow(dc, CMD + i as i32, *r, cb, pal().hover, sc(8), hot == CMD + i as i32);
            text(dc, CMD_GLYPHS[i], *r, if i == 4 && hot == CMD + i as i32 { winrust_common::style::BAD } else { pal().text }, DT_CENTER);
        }
    }
    paint_drop_btn(dc, SORT_BTN, l.sort_btn, cb, hot, "\u{E8CB}", pal().text, "Sort", f_small, f_txt, f_small);
    paint_drop_btn(dc, VIEW, l.view, cb, hot, if thumbs { "\u{E8FD}" } else { "\u{E80A}" }, pal().accent, if thumbs { "Grid" } else { "List" }, f_small, f_txt, f_small);
    fill_alpha(dc, l.more_btn, mix(pal().bg, pal().text, if hot == MORE_BTN { 0.14 } else { 0.055 }), sc(10), if glass == 0 { 255 } else { 120 });
    SelectObject(dc, f_glyph);
    text(dc, "\u{E712}", l.more_btn, pal().text, DT_CENTER);

    let focused = !edit.is_null() && GetFocus() == edit;
    let f = hv(2000, focused);
    fill_alpha(dc, l.pill, pill(), sc(12), if glass == 0 || focused { 255 } else { 145 });
    if focused {
        stroke_round(dc, l.pill, pal().accent, sc(12), 215, 1.3);
    }
    SelectObject(dc, f_glyph);
    let searching = SEARCHING.with_borrow(|s| s.clone());
    text(dc, if searching.is_some() { "\u{E721}" } else { "\u{E838}" }, rc(l.pill.left + sc(10), l.pill.top, l.pill.left + sc(36), l.pill.bottom), mix(pal().accent, pal().text, f * 0.4), DT_CENTER);
    CRUMBS.with_borrow_mut(|crumbs| {
        crumbs.clear();
        if !focused {
            let (x0, x1) = (l.pill.left + sc(38), l.pill.right - sc(10));
            let (t, b) = (l.pill.top + sc(4), l.pill.bottom - sc(4));
            if let Some(q) = &searching {
                SelectObject(dc, f_txt);
                text(dc, &format!("Results for \u{201C}{q}\u{201D}"), rc(x0 + sc(6), l.pill.top, x1, l.pill.bottom), pal().accent, DT_LEFT);
            } else {
                thread_local! {
                    static CRUMB_CACHE: RefCell<(PathBuf, Vec<(String, PathBuf)>)> = const { RefCell::new((PathBuf::new(), Vec::new())) };
                }
                CRUMB_CACHE.with_borrow_mut(|cache| {
                    if cache.0 != dir {
                        cache.0 = dir.clone();
                        cache.1 = crumbs_of(&dir);
                    }
                    let parts = &cache.1;
                    let width = |s: &str| {
                        let mut r = rc(0, 0, 0, 0);
                        WBUF.with_borrow_mut(|b| {
                            b.clear();
                            b.extend(s.encode_utf16());
                            DrawTextW(dc, b.as_ptr(), b.len() as i32, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
                        });
                        r.right + sc(14)
                    };
                    let chev = sc(16);
                    SelectObject(dc, f_txt);
                    let ws: Vec<i32> = parts.iter().map(|p| width(&p.0)).collect();
                    let mut first = 0;
                    while first + 1 < parts.len() && ws[first..].iter().sum::<i32>() + chev * (parts.len() - first) as i32 + width("\u{2026}") > x1 - x0 { first += 1; }
                    let mut shown: Vec<(&str, &PathBuf, i32)> = Vec::with_capacity(parts.len() - first + 1);
                    if first > 0 { shown.push(("\u{2026}", &parts[first - 1].1, width("\u{2026}"))); }
                    shown.extend(parts[first..].iter().zip(&ws[first..]).map(|(p, &wd)| (p.0.as_str(), &p.1, wd)));
                    let mut x = x0;
                    let last = shown.len().saturating_sub(1);
                    for (i, (label, path, wd)) in shown.into_iter().enumerate() {
                        let r = rc(x, t, (x + wd).min(x1), b);
                        let is_last = i == last;
                        if is_last || hot == CRUMB + i as i32 {
                            fill_alpha(dc, r, mix(pill(), if is_last { pal().accent } else { pal().text }, if is_last { 0.16 } else { 0.10 }), sc(8), if glass == 0 { 255 } else { 150 });
                        }
                        SelectObject(dc, f_txt);
                        text(dc, label, r, if is_last { pal().text } else { mix(pal().dim, pal().text, if hot == CRUMB + i as i32 { 1.0 } else { 0.45 }) }, DT_CENTER);
                        crumbs.push((r, path.clone()));
                        x = r.right;
                        if !is_last {
                            SelectObject(dc, f_small);
                            text(dc, "\u{E76C}", rc(x, t, x + chev, b), mix(pal().dim, pill(), 0.3), DT_CENTER);
                            x += chev;
                        }
                    }
                });
            }
        }
    });

    present_alpha(wdc, 0, 0, cr.right, cr.bottom, dc, glass);
    SelectObject(dc, of);
    if BUSY.get() { SetTimer(hwnd, 4, 16, None); } else { KillTimer(hwnd, 4); }
    EndPaint(hwnd, &ps);
}

pub unsafe fn paint_status(h: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(h, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let sh = sc(STATUS_H).max(1);
    let strip_y = (cr.bottom - sh).max(0);
    let cw = cr.right.max(1);
    let glass = ex_glass();
    let clear_px = if glass == 0 { argb_col(pal().bg, 255) } else { 0 };
    let dc = STATUS_BUF.with_borrow_mut(|b| b.begin(wdc, cw, sh, clear_px));
    let dock = rc(sc(10), sc(2), cw - sc(10), sh - sc(6));
    draw_glass_panel(dc, dock, sc(12), pal().bg, glass, false);
    let snap = ST.with(|c| {
        c.try_borrow().ok().map(|s| {
            let (mut n, mut bytes) = (0usize, 0u64);
            if s.dir == Path::new(crate::THIS_PC_KEY) {
                if let Some(r) = usize::try_from(PC_SEL.get()).ok().and_then(|i| s.rows.get(i)).filter(|r| !r.hdr) {
                    n = 1;
                    if !r.dir { bytes += r.size; }
                }
            } else if !crate::desk() {
                DETAILS_SEL.with_borrow(|sel| {
                    for &i in sel {
                        if let Some(r) = s.rows.get(i).filter(|r| !r.hdr) {
                            n += 1;
                            if !r.dir { bytes += r.size; }
                        }
                    }
                });
            } else {
                let mut i = -1isize;
                loop {
                    i = SendMessageW(s.list, LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as isize);
                    let Some(r) = usize::try_from(i).ok().and_then(|i| s.rows.get(i)) else { break };
                    if r.hdr { continue; }
                    n += 1;
                    if !r.dir { bytes += r.size; }
                }
            }
            (s.rows.iter().filter(|r| !r.hdr).count(), n, bytes)
        })
    });
    if let Some((n, sel, bytes)) = snap {
        let pct_opt = crate::jobs::progress_pct();
        if let Some(pct) = pct_opt {
            SetPropW(h, w("WinRustProgress").as_ptr(), (pct as usize + 1) as HANDLE);
        } else {
            RemovePropW(h, w("WinRustProgress").as_ptr());
        }
        let selected = |s: usize| format!("{} selected", s);
        let left = match (sel, bytes) {
            (0, _) => items_text(n),
            (s, 0) => format!("{}  \u{00B7}  {}", items_text(n), selected(s)),
            (s, b) => format!("{}  \u{00B7}  {}  \u{00B7}  {}", items_text(n), selected(s), size_text(b)),
        };
        let left = crate::jobs::status_text().unwrap_or(left);
        let by = ["Name", "Date", "Type", "Size"][SORT_COL.load(Relaxed).min(3)];
        let sort_lbl = format!("{by} {}", if SORT_ASC.load(Relaxed) { "\u{2191}" } else { "\u{2193}" });
        let mut sf = STATUS_FONT.get();
        if sf == 0 {
            sf = font(12, 400, ui_face());
            STATUS_FONT.set(sf);
        }
        let of = SelectObject(dc, sf as HFONT);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut calc_r = rc(0, 0, 0, 0);
        WBUF.with_borrow_mut(|b| {
            b.clear();
            b.extend(left.encode_utf16());
            DrawTextW(dc, b.as_ptr(), b.len() as i32, &mut calc_r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        });
        let pill_w = (calc_r.right + sc(18)).clamp(sc(64), (cw - sc(130)).max(sc(80)));
        let lpill = rc(dock.left + sc(8), dock.top + sc(4), dock.left + sc(8) + pill_w, dock.bottom - sc(4));
        if sel > 0 || pct_opt.is_some() {
            fill_alpha(dc, lpill, mix(pal().bg, pal().accent, 0.14), sc(7), if glass == 0 { 255 } else { 150 });
        }
        if let Some(pct) = pct_opt {
            let pw = ((lpill.right - lpill.left) as u32 * (pct.min(100) as u32) / 100) as i32;
            fill_alpha(dc, rc(lpill.left, lpill.top, lpill.left + pw.max(sc(4)), lpill.bottom), pal().accent, sc(7), 90);
        }
        text(dc, &left, rc(lpill.left + sc(8), dock.top, lpill.right - sc(4), dock.bottom), if sel > 0 { pal().text } else { pal().dim }, DT_LEFT);

        let r_sort = rc(dock.right - sc(78), dock.top + sc(4), dock.right - sc(8), dock.bottom - sc(4));
        text(dc, &sort_lbl, r_sort, pal().dim, DT_CENTER);
        SelectObject(dc, of);
    }
    present_alpha(wdc, 0, strip_y, cw, sh, dc, glass);
    EndPaint(h, &ps);
}

pub unsafe fn status_dirty(h: HWND) {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    let strip = rc(0, cr.bottom - sc(STATUS_H), cr.right, cr.bottom);
    InvalidateRect(h, &strip, 0);
}

pub unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    let layout_now = || {
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(h, &mut r);
        layout(r.right, ST.with(|c| c.try_borrow().map_or(1, |s| s.tabs.len())))
    };
    match m {
        WM_NCHITTEST if !crate::desk() && edge_hit(h, lp) => return HTTRANSPARENT as isize,
        WM_PAINT => paint_chrome(h),
        WM_ERASEBKGND => return 1,
        WM_SIZE => { place_edit(h); InvalidateRect(h, ptr::null(), 0); }
        WM_TIMER if wp == 4 => { InvalidateRect(h, ptr::null(), 0); }
        WM_MOUSEMOVE => {
            let k = match hit(&layout_now(), x, y) { NONE => crumb_at(x, y).map_or(NONE, |i| CRUMB + i as i32), k => k };
            if !TRACK_CHROME.replace(true) {
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
            }
            if HOT.replace(k) != k { InvalidateRect(h, ptr::null(), 0); }
        }
        WM_MOUSELEAVE => {
            TRACK_CHROME.set(false);
            HOT.set(NONE);
            InvalidateRect(h, ptr::null(), 0);
        }
        WM_LBUTTONDBLCLK => {
            let l = layout_now();
            if y < sc(40) && hit(&l, x, y) == NONE {
                let p = GetParent(h);
                SendMessageW(p, WM_SYSCOMMAND, if IsZoomed(p) != 0 { SC_RESTORE } else { SC_MAXIMIZE } as usize, 0);
            }
        }
        WM_LBUTTONDOWN | WM_MBUTTONDOWN => {
            let l = layout_now();
            let k = hit(&l, x, y);
            if k == WIN_MIN || k == WIN_MAX || k == WIN_CLOSE {
                let p = GetParent(h);
                let cmd = match k {
                    WIN_MIN => SC_MINIMIZE,
                    WIN_MAX => if IsZoomed(p) != 0 { SC_RESTORE } else { SC_MAXIMIZE },
                    _ => SC_CLOSE,
                };
                PostMessageW(p, WM_SYSCOMMAND, cmd as usize, 0);
                return 0;
            }
            if k == NONE {
                if y < sc(40) && m == WM_LBUTTONDOWN {
                    ReleaseCapture();
                    SendMessageW(GetParent(h), WM_NCLBUTTONDOWN, HTCAPTION as usize, 0);
                    return 0;
                }
                if let Some(i) = crumb_at(x, y) {
                    PRESS.set((CRUMB + i as i32, now()));
                    PostMessageW(GetParent(h), WM_UI, 21, i as isize);
                } else if inside(&l.pill, x, y) {
                    let edit = ST.with(|c| c.try_borrow().map_or(ptr::null_mut(), |s| s.edit));
                    SetFocus(edit);
                    SendMessageW(edit, EM_SETSEL, 0, -1);
                }
                InvalidateRect(h, ptr::null(), 0);
                return 0;
            }
            PRESS.set((k, now()));
            InvalidateRect(h, ptr::null(), 0);
            if m == WM_LBUTTONDOWN && matches!(k, GLASS_BTN | NEW_BTN | SORT_BTN | VIEW | MORE_BTN) {
                CHROME_MENU_DOWN.set(k);
                SetCapture(h);
                return 0;
            }
            let (act, idx) = match k {
                k if (CMD..CMD + 5).contains(&k) => (k as usize - CMD as usize + 10, 0), BACK => (4, 0), FWD => (5, 0), UP => (6, 0), RELOAD => (7, 0), SEARCH => (9, 0), VIEW => (8, 0), PLUS => (3, 0), NEW_BTN => (16, 0), SORT_BTN => (17, 0), MORE_BTN => (18, 0), GLASS_BTN => (19, 0),
                k if k >= CLOSE => (2, (k - CLOSE) as isize),
                k => (if m == WM_MBUTTONDOWN { 2 } else { 1 }, (k - TAB) as isize),
            };
            PostMessageW(GetParent(h), WM_UI, act, idx);
        }
        WM_LBUTTONUP => {
            let down = CHROME_MENU_DOWN.replace(NONE);
            if down != NONE {
                ReleaseCapture();
                let l = layout_now();
                let k = hit(&l, x, y);
                if k == down {
                    let act = match k {
                        VIEW => Some(8),
                        NEW_BTN => Some(16),
                        SORT_BTN => Some(17),
                        MORE_BTN => Some(18),
                        GLASS_BTN => Some(19),
                        _ => None,
                    };
                    if let Some(a) = act {
                        PostMessageW(GetParent(h), WM_UI, a, 0);
                    }
                }
            }
        }
        WM_COMMAND if (wp >> 16) == 0x0100 || (wp >> 16) == 0x0200 => {
            ShowWindow(lp as HWND, if (wp >> 16) == 0x0100 { SW_SHOW } else { SW_HIDE });
            InvalidateRect(h, ptr::null(), 0);
        }
        WM_CTLCOLOREDIT => {
            let dc = wp as HDC;
            SetTextColor(dc, pal().text);
            SetBkColor(dc, pill());
            if BRUSH.get() == 0 { BRUSH.set(CreateSolidBrush(pill()) as isize); }
            return BRUSH.get();
        }
        WM_RBUTTONUP => return 0,
        WM_CONTEXTMENU => {
            let edit = ST.with(|c| c.try_borrow().map_or(ptr::null_mut(), |s| s.edit));
            if wp as HWND != edit { return 0; }
            return DefWindowProcW(h, m, wp, lp);
        }
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}

#[derive(Clone)]
pub struct MenuItem {
    pub id: usize,
    pub label: String,
    pub glyph: &'static str,
    pub sep: bool,
    pub danger: bool,
    pub checked: bool,
    pub disabled: bool,
    pub sub: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(id: usize, label: impl Into<String>, glyph: &'static str) -> Self {
        Self { id, label: label.into(), glyph, sep: false, danger: false, checked: false, disabled: false, sub: Vec::new() }
    }
    pub fn sep(mut self) -> Self { self.sep = true; self }
    pub fn danger(mut self) -> Self { self.danger = true; self }
    pub fn checked(mut self, on: bool) -> Self { self.checked = on; self }
    pub fn disabled(mut self, off: bool) -> Self { self.disabled = off; self }
    pub fn sub(mut self, items: Vec<MenuItem>) -> Self { self.sub = items; self }
}

struct MenuState<'a> {
    items: &'a [MenuItem],
    ys: Vec<(i32, i32)>,
    tot_h: i32,
    scroll: i32,
    hot: isize,
    picked: Option<usize>,
    done: bool,
    sub_hwnd: HWND,
    sub_idx: isize,
    tracking: bool,
    is_sub: bool,
}

fn menu_fonts() -> (HFONT, HFONT) {
    let mut mf = MENU_FONTS.get();
    if mf[0] == 0 {
        mf = [font(13, 400, ui_face()), font(13, 400, winrust_common::style::icon_face())];
        MENU_FONTS.set(mf);
    }
    (mf[0] as HFONT, mf[1] as HFONT)
}

unsafe extern "system" fn menu_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_NCCREATE {
        let cs = &*(lp as *const CREATESTRUCTW);
        SetWindowLongPtrW(h, GWLP_USERDATA, cs.lpCreateParams as isize);
        return 1;
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut MenuState<'_>;
    if ptr.is_null() { return DefWindowProcW(h, m, wp, lp); }
    match m {
        WM_ERASEBKGND => return 1,
        0x0021 => {
            if (*ptr).is_sub { return 3; }
            DefWindowProcW(h, m, wp, lp)
        }
        WM_PAINT => {
            let st = &mut *ptr;
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let wdc = BeginPaint(h, &mut ps);
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(h, &mut cr);
            thread_local! {
                static MENU_BUF: RefCell<BackBuf> = const { RefCell::new(BackBuf::new()) };
            }
            let dc = MENU_BUF.with_borrow_mut(|b| b.get(wdc, cr.right, cr.bottom));
            let bg_col = if winrust_common::style::style().light() { winrust_common::style::card() } else { mix(pal().bg, pal().text, 0.05) };
            SetDCBrushColor(dc, bg_col);
            FillRect(dc, &cr, GetStockObject(DC_BRUSH as i32) as HBRUSH);
            SetBkMode(dc, TRANSPARENT as i32);
            let (f_txt, f_ico) = menu_fonts();
            let of = SelectObject(dc, f_txt);
            let max_s = (st.tot_h - cr.bottom).max(0);
            st.scroll = st.scroll.clamp(0, max_s);
            for (i, it) in st.items.iter().enumerate() {
                let (y0, y1) = (st.ys[i].0 - st.scroll, st.ys[i].1 - st.scroll);
                if y1 < 0 || y0 > cr.bottom {
                    continue;
                }
                if it.sep {
                    fill(dc, rc(sc(8), y0 - sc(3), cr.right - sc(8), y0 - sc(2)), mix(bg_col, pal().text, 0.10), 0);
                }
                let r = rc(sc(4), y0, cr.right - sc(4), y1);
                if st.hot == i as isize && !it.disabled {
                    fill(dc, r, mix(bg_col, pal().text, 0.09), sc(6));
                }
                let fg = if it.disabled { off() } else if it.danger { winrust_common::style::BAD } else { pal().text };
                let ico_c = if it.disabled { off() } else if it.danger { fg } else { mix(pal().dim, pal().text, 0.7) };
                SelectObject(dc, f_ico);
                let g = if it.checked && it.glyph.is_empty() { "\u{E73E}" } else { it.glyph };
                text(dc, g, rc(r.left + sc(6), r.top, r.left + sc(26), r.bottom), if it.checked { pal().accent } else { ico_c }, DT_CENTER);
                SelectObject(dc, f_txt);
                let right_pad = if it.sub.is_empty() { sc(8) } else { sc(22) };
                text(dc, &it.label, rc(r.left + sc(30), r.top, r.right - right_pad, r.bottom), fg, DT_LEFT);
                if !it.sub.is_empty() {
                    SelectObject(dc, f_ico);
                    text(dc, "\u{E76C}", rc(r.right - sc(20), r.top, r.right - sc(4), r.bottom), pal().dim, DT_CENTER);
                }
            }
            draw_vthumb(dc, cr, st.tot_h, st.scroll, max_s, bg_col, sc(18), sc(3), sc(1), sc(3), sc(2));
            BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
            SelectObject(dc, of);
            EndPaint(h, &ps);
            0
        }
        WM_MOUSEMOVE => {
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32 + (*ptr).scroll;
            let hit = (*ptr).ys.iter().position(|&(a, b)| y >= a && y < b).map_or(-1, |i| i as isize);
            if !(*ptr).tracking {
                (*ptr).tracking = true;
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
            }
            if !(*ptr).sub_hwnd.is_null() && hit != (*ptr).sub_idx {
                let sub = (*ptr).sub_hwnd;
                SendMessageW(sub, WM_CLOSE, 0, 0);
            }
            if (*ptr).hot != hit {
                (*ptr).hot = hit;
                InvalidateRect(h, ptr::null(), 0);
                if hit >= 0 && !(*ptr).items[hit as usize].sub.is_empty() && !(*ptr).items[hit as usize].disabled {
                    if (*ptr).sub_hwnd.is_null() || (*ptr).sub_idx != hit {
                        SetTimer(h, 9, 220, None);
                    }
                } else {
                    KillTimer(h, 9);
                }
            }
            0
        }
        WM_MOUSEWHEEL => {
            let st = &mut *ptr;
            let mut cr: RECT = std::mem::zeroed();
            GetClientRect(h, &mut cr);
            let max_s = (st.tot_h - cr.bottom).max(0);
            if max_s > 0 {
                let delta = ((wp >> 16) as u16) as i16 as i32;
                let step = (-delta * sc(36)) / 120;
                let next = (st.scroll + step).clamp(0, max_s);
                if st.scroll != next {
                    st.scroll = next;
                    InvalidateRect(h, ptr::null(), 0);
                }
            }
            0
        }
        WM_TIMER if wp == 9 => {
            KillTimer(h, 9);
            let hot = (*ptr).hot;
            if hot >= 0 && (*ptr).sub_hwnd.is_null() && !(*ptr).items[hot as usize].sub.is_empty() && !(*ptr).items[hot as usize].disabled {
                open_submenu(h, ptr, hot as usize);
            }
            0
        }
        WM_MOUSELEAVE => {
            (*ptr).tracking = false;
            KillTimer(h, 9);
            if (*ptr).sub_hwnd.is_null() && (*ptr).hot != -1 {
                (*ptr).hot = -1;
                InvalidateRect(h, ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            KillTimer(h, 9);
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32 + (*ptr).scroll;
            if let Some(i) = (*ptr).ys.iter().position(|&(a, b)| y >= a && y < b) {
                if !(*ptr).items[i].disabled {
                    if !(*ptr).items[i].sub.is_empty() {
                        if (*ptr).sub_hwnd.is_null() {
                            open_submenu(h, ptr, i);
                        }
                        return 0;
                    }
                    if !(*ptr).sub_hwnd.is_null() {
                        let sub = (*ptr).sub_hwnd;
                        SendMessageW(sub, WM_CLOSE, 0, 0);
                    }
                    (*ptr).picked = Some((*ptr).items[i].id);
                    (*ptr).done = true;
                }
            } else {
                if !(*ptr).sub_hwnd.is_null() {
                    let sub = (*ptr).sub_hwnd;
                    SendMessageW(sub, WM_CLOSE, 0, 0);
                }
                (*ptr).done = true;
            }
            0
        }
        WM_KEYDOWN => {
            match wp as u16 {
                0x1B => {
                    if !(*ptr).sub_hwnd.is_null() {
                        let sub = (*ptr).sub_hwnd;
                        SendMessageW(sub, WM_CLOSE, 0, 0);
                    } else {
                        (*ptr).done = true;
                    }
                }
                0x27 if (*ptr).hot >= 0 && (*ptr).sub_hwnd.is_null() && !(*ptr).items[(*ptr).hot as usize].sub.is_empty() && !(*ptr).items[(*ptr).hot as usize].disabled => {
                    open_submenu(h, ptr, (*ptr).hot as usize);
                }
                0x0D if (*ptr).hot >= 0 && !(*ptr).items[(*ptr).hot as usize].disabled => {
                    let hot = (*ptr).hot as usize;
                    if !(*ptr).items[hot].sub.is_empty() {
                        if (*ptr).sub_hwnd.is_null() {
                            open_submenu(h, ptr, hot);
                        }
                    } else {
                        (*ptr).picked = Some((*ptr).items[hot].id);
                        (*ptr).done = true;
                    }
                }
                0x26 if !(&(*ptr).items).is_empty() => {
                    (*ptr).hot = if (*ptr).hot <= 0 { (&(*ptr).items).len() as isize - 1 } else { (*ptr).hot - 1 };
                    InvalidateRect(h, ptr::null(), 0);
                }
                0x28 if !(&(*ptr).items).is_empty() => {
                    (*ptr).hot = if (*ptr).hot < 0 || (*ptr).hot + 1 >= (&(*ptr).items).len() as isize { 0 } else { (*ptr).hot + 1 };
                    InvalidateRect(h, ptr::null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_KILLFOCUS | WM_ACTIVATE if !(*ptr).is_sub && (m == WM_KILLFOCUS || (wp & 0xFFFF) == 0) => {
            if !(*ptr).sub_hwnd.is_null() {
                let sub = (*ptr).sub_hwnd;
                SendMessageW(sub, WM_CLOSE, 0, 0);
            }
            (*ptr).done = true;
            ShowWindow(h, SW_HIDE);
            0
        }
        WM_CLOSE => {
            if !(*ptr).sub_hwnd.is_null() {
                let sub = (*ptr).sub_hwnd;
                SendMessageW(sub, WM_CLOSE, 0, 0);
            }
            (*ptr).done = true;
            ShowWindow(h, SW_HIDE);
            0
        }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

unsafe fn open_submenu(h: HWND, ptr: *mut MenuState<'_>, idx: usize) {
    let mut wr: RECT = std::mem::zeroed();
    GetWindowRect(h, &mut wr);
    let y0 = (&(*ptr).ys)[idx].0 - (*ptr).scroll;
    (*ptr).sub_idx = idx as isize;
    let sub_items = &(*ptr).items[idx].sub;
    let res = popup_menu_at(h, sub_items, Some((wr.right - sc(4), wr.top + y0 - sc(4))), Some(wr.left + sc(4)));
    (*ptr).sub_hwnd = ptr::null_mut();
    (*ptr).sub_idx = -1;
    if res.is_some() {
        (*ptr).picked = res;
        (*ptr).done = true;
    }
}

pub unsafe fn popup_menu(owner: HWND, items: &[MenuItem]) -> Option<usize> {
    popup_menu_at(owner, items, None, None)
}

thread_local! {
    static ACTIVE_MENU: Cell<isize> = const { Cell::new(0) };
    static MENU_OPENING: Cell<bool> = const { Cell::new(false) };
}

pub unsafe fn popup_menu_at(owner: HWND, items: &[MenuItem], pos: Option<(i32, i32)>, flip_x: Option<i32>) -> Option<usize> {
    if items.is_empty() { return None; }
    if pos.is_none() {
        let prev = ACTIVE_MENU.get() as HWND;
        if !prev.is_null() && IsWindow(prev) != 0 {
            SendMessageW(prev, WM_CLOSE, 0, 0);
        }
        if MENU_OPENING.get() {
            return None;
        }
        MENU_OPENING.set(true);
    }
    static REG: std::sync::Once = std::sync::Once::new();
    let cls = w("WinRustExplorerMenu");
    REG.call_once(|| {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(menu_proc);
        wc.lpszClassName = cls.as_ptr();
        wc.hCursor = LoadCursorW(ptr::null_mut(), IDC_ARROW);
        RegisterClassExW(&wc);
    });
    let mut pt: POINT = std::mem::zeroed();
    if let Some((px, py)) = pos {
        pt = POINT { x: px, y: py };
    } else {
        GetCursorPos(&mut pt);
    }
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    GetMonitorInfoW(mon, &mut mi);
    let wa = mi.rcWork;
    let wa_w = (wa.right - wa.left - sc(8)).max(sc(160));
    let wa_h = (wa.bottom - wa.top - sc(8)).max(sc(120));

    let dc = GetDC(ptr::null_mut());
    let (f, _) = menu_fonts();
    let of = SelectObject(dc, f);
    let mut max_w = sc(168);
    for it in items {
        let mut r = rc(0, 0, 0, 0);
        WBUF.with_borrow_mut(|b| {
            b.clear();
            b.extend(it.label.encode_utf16());
            DrawTextW(dc, b.as_ptr(), b.len() as i32, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        });
        let extra = if it.sub.is_empty() { sc(54) } else { sc(70) };
        max_w = max_w.max(r.right + extra);
    }
    SelectObject(dc, of);
    ReleaseDC(ptr::null_mut(), dc);

    let mut row_h = sc(26);
    let mut gap = sc(1);
    let mut sep_h = sc(5);
    let calc_ys = |rh: i32, gp: i32, sh: i32| {
        let mut y = sc(4);
        let mut ys = Vec::with_capacity(items.len());
        for it in items {
            if it.sep { y += sh; }
            ys.push((y, y + rh));
            y += rh + gp;
        }
        (ys, y + sc(4))
    };
    let (mut ys, mut tot_h) = calc_ys(row_h, gap, sep_h);
    if tot_h > wa_h {
        row_h = sc(22);
        gap = 0;
        sep_h = sc(3);
        (ys, tot_h) = calc_ys(row_h, gap, sep_h);
    }
    let mw = max_w.min(sc(300)).min(wa_w);
    let mh = tot_h.min(wa_h);
    let x = if let Some(fx) = flip_x {
        if pt.x + mw <= wa.right - sc(4) { pt.x } else { (fx - mw).max(wa.left + sc(4)) }
    } else {
        pt.x.min(wa.right - mw - sc(4)).max(wa.left + sc(4))
    };
    let y = if pt.y + mh <= wa.bottom - sc(4) {
        pt.y.max(wa.top + sc(4))
    } else if pt.y - mh >= wa.top + sc(4) {
        pt.y - mh
    } else {
        (wa.bottom - mh - sc(4)).max(wa.top + sc(4))
    };

    let is_sub = pos.is_some();
    let mut st = MenuState { items, ys, tot_h, scroll: 0, hot: -1, picked: None, done: false, sub_hwnd: ptr::null_mut(), sub_idx: -1, tracking: false, is_sub };
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | if is_sub { 0x0800_0000 } else { 0 };
    let hw = CreateWindowExW(
        ex,
        cls.as_ptr(),
        ptr::null(),
        WS_POPUP | WS_CLIPSIBLINGS,
        x, y, mw, mh,
        owner,
        ptr::null_mut(),
        ptr::null_mut(),
        &mut st as *mut _ as *mut _,
    );
    if hw.is_null() {
        if !is_sub { MENU_OPENING.set(false); }
        return None;
    }
    winrust_common::disable_dwm_transitions(hw);
    if is_sub {
        let op = GetWindowLongPtrW(owner, GWLP_USERDATA) as *mut MenuState<'_>;
        if !op.is_null() { (*op).sub_hwnd = hw; }
    } else {
        ACTIVE_MENU.set(hw as isize);
    }
    let rad = if winrust_common::style::style().square() { 1 } else { 2 };
    DwmSetWindowAttribute(hw, 33, &rad as *const _ as _, 4);
    let bdr = mix(pal().bg, pal().text, 0.14) as i32;
    DwmSetWindowAttribute(hw, 34, &bdr as *const _ as _, 4);
    if is_sub {
        ShowWindow(hw, 8);
    } else {
        ShowWindow(hw, SW_SHOW);
        SetFocus(hw);
    }
    let mut msg: MSG = std::mem::zeroed();
    while !st.done && GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if is_sub {
        let op = GetWindowLongPtrW(owner, GWLP_USERDATA) as *mut MenuState<'_>;
        if !op.is_null() && (*op).sub_hwnd == hw { (*op).sub_hwnd = ptr::null_mut(); }
    } else {
        if ACTIVE_MENU.get() == hw as isize {
            ACTIVE_MENU.set(0);
        }
        MENU_OPENING.set(false);
    }
    DestroyWindow(hw);
    st.picked
}

pub const NAV_W: i32 = 228;
const NAV_ROW: i32 = 34;
const NAV_HEAD: i32 = 30;

struct NavItem { title: String, path: PathBuf, glyph: &'static str }

fn nav_h(it: &NavItem) -> i32 {
    sc(if it.path.as_os_str().is_empty() { NAV_HEAD } else { NAV_ROW })
}

thread_local! {
    static NAV: RefCell<Vec<NavItem>> = const { RefCell::new(Vec::new()) };
    static NAVWND: Cell<isize> = const { Cell::new(0) };
    static NAVHOT: Cell<i32> = const { Cell::new(-1) };
    static NAVSCROLL: Cell<i32> = const { Cell::new(0) };
}

pub fn nav_hwnd() -> HWND { NAVWND.get() as HWND }

fn nav_total_h() -> i32 {
    sc(24) + NAV.with_borrow(|n| n.iter().map(nav_h).sum::<i32>())
}

unsafe fn nav_max_scroll(h: HWND) -> i32 {
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(h, &mut cr);
    (nav_total_h() - (cr.bottom - sc(8)).max(0)).max(0)
}

fn fmt_cap(b: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let v = b as f64;
    if v >= TB { format!("{:.1} TB", v / TB) }
    else if v >= 10.0 * GB { format!("{:.0} GB", v / GB) }
    else if v >= GB { format!("{:.1} GB", v / GB) }
    else if v >= MB { format!("{:.0} MB", v / MB) }
    else { format!("{:.0} KB", (v / KB).max(1.0)) }
}

fn pins_file() -> Option<PathBuf> { env::var_os("APPDATA").map(|a| PathBuf::from(a).join("WinRust").join("rust-explorer-pins.txt")) }

pub fn pins() -> Vec<PathBuf> {
    pins_file().and_then(|f| fs::read_to_string(f).ok()).map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
}

pub fn toggle_pin(p: &Path) {
    let mut v = pins();
    if let Some(i) = v.iter().position(|x| x == p) { v.remove(i); } else { v.push(p.to_path_buf()); }
    if let Some(f) = pins_file() {
        if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
        let _ = fs::write(f, v.iter().map(|x| x.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n"));
    }
    let h = NAVWND.get() as HWND;
    if !h.is_null() { nav_init(h); nav_dirty(); }
}

pub fn nav_init(h: HWND) {
    NAVWND.set(h as isize);
    let home = PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default());
    let head = |lbl: &str| NavItem { title: lbl.into(), path: PathBuf::new(), glyph: "" };
    let mut v = vec![head("Quick access"), NavItem { title: "Home".into(), path: home.clone(), glyph: "\u{E80F}" }];
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos};
    let known = [
        ("Desktop", &FOLDERID_Desktop, "\u{E7F4}"),
        ("Downloads", &FOLDERID_Downloads, "\u{E896}"),
        ("Documents", &FOLDERID_Documents, "\u{E8A5}"),
        ("Pictures", &FOLDERID_Pictures, "\u{E91B}"),
        ("Music", &FOLDERID_Music, "\u{E8D6}"),
        ("Videos", &FOLDERID_Videos, "\u{E714}"),
    ];
    for (lbl, id, g) in known {
        let Some(p) = crate::sh::known_dir(id).filter(|p| p.is_dir()) else { continue };
        v.push(NavItem { title: lbl.into(), path: p, glyph: g });
    }
    for p in pins() {
        if p.is_dir() { v.push(NavItem { title: p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned()), path: p, glyph: "\u{E718}" }); }
    }
    v.push(NavItem { title: "This PC".into(), path: PathBuf::from(crate::THIS_PC_KEY), glyph: "\u{E7F4}" });
    unsafe {
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
        let mask = GetLogicalDrives();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 { continue; }
            let letter = (b'A' + i as u8) as char;
            let root = format!("{letter}:\\");
            let ty = GetDriveTypeW(w(&root).as_ptr());
            if ty == 4 {
                v.push(NavItem { title: format!("Network Drive ({}:)", letter), path: PathBuf::from(root), glyph: "\u{E8CE}" });
                continue;
            }
            if !matches!(ty, 2 | 3 | 5 | 6) { continue; }
            let mut label = [0u16; 64];
            let ok = GetVolumeInformationW(w(&root).as_ptr(), label.as_mut_ptr(), 64, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), 0);
            let name = if ok != 0 { wstr(label.as_ptr()) } else { String::new() };
            let base = if name.is_empty() { "Local Disk" } else { &name };
            v.push(NavItem { title: format!("{base} ({letter}:)"), path: PathBuf::from(root), glyph: if ty == 5 { "\u{E958}" } else { "\u{EDA2}" } });
        }
    }
    NAV.with_borrow_mut(|n| *n = v);
}

pub fn nav_path(i: usize) -> Option<PathBuf> {
    NAV.with_borrow(|n| n.get(i).map(|x| x.path.clone()).filter(|p| !p.as_os_str().is_empty()))
}

pub fn nav_dirty() {
    let h = NAVWND.get() as HWND;
    if !h.is_null() { unsafe { InvalidateRect(h, ptr::null(), 0) }; }
}

pub unsafe fn layout_children(cw: i32, ch: i32) {
    let (chrome, list) = ST.with(|c| c.try_borrow().map_or((ptr::null_mut(), ptr::null_mut()), |s| (s.tab, s.list)));
    let nav = NAVWND.get() as HWND;
    let (top, status) = (sc(CHROME_H), sc(STATUS_H));
    let nw = if cw >= sc(920) { sc(NAV_W) } else if cw >= sc(640) { sc(180) } else { 0 };
    let h = (ch - top - status).max(0);
    MoveWindow(chrome, 0, 0, cw, top, 1);
    MoveWindow(nav, 0, top, nw, h, 1);
    MoveWindow(list, nw, top, cw - nw, h, 1);
}

fn nav_hit(y: i32) -> Option<usize> {
    let mut top = sc(12) - NAVSCROLL.get();
    NAV.with_borrow(|n| {
        for (i, it) in n.iter().enumerate() {
            let hgt = nav_h(it);
            if y >= top && y < top + hgt { return (!it.path.as_os_str().is_empty()).then_some(i); }
            top += hgt;
        }
        None
    })
}

unsafe fn paint_nav(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let wdc = BeginPaint(hwnd, &mut ps);
    let mut cr: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut cr);
    BUSY.set(false);
    let glass = ex_glass();
    let clear_px = if glass == 0 { argb_col(pal().bg, 255) } else { 0 };
    let dc = NAV_BUF.with_borrow_mut(|b| b.begin(wdc, cr.right, cr.bottom, clear_px));
    if glass == 0 {
        winrust_common::style::backdrop(dc, cr, sc(100) as f32 / 100.0);
    }
    let card_r = rc(sc(10), sc(4), cr.right - sc(6), cr.bottom - sc(8));
    draw_glass_panel(dc, card_r, sc(16), pal().bg, glass, false);
    SetBkMode(dc, TRANSPARENT as i32);
    let mut nf = NAV_FONTS.get();
    if nf[0] == 0 {
        nf = [font(13, 400, ui_face()), font(11, 600, ui_face()), font(14, 400, winrust_common::style::icon_face())];
        NAV_FONTS.set(nf);
    }
    let [f_txt, f_head, f_glyph] = [nf[0] as HFONT, nf[1] as HFONT, nf[2] as HFONT];
    let of = SelectObject(dc, f_txt);
    let cur = ST.with(|c| c.try_borrow().ok().map(|s| s.dir.to_string_lossy().to_lowercase())).unwrap_or_default();
    let hot = NAVHOT.get();
    let max_s = nav_max_scroll(hwnd);
    let scroll = NAVSCROLL.get().clamp(0, max_s);
    NAVSCROLL.set(scroll);
    let fg = EX_G.get();
    if !fg.is_null() {
        let clip_p = round_path_rect(rc(card_r.left + sc(2), card_r.top + sc(4), card_r.right - sc(2), card_r.bottom - sc(4)), sc(14) as f32);
        if !clip_p.is_null() {
            GdipSetClipPath(fg, clip_p, CombineModeReplace);
            GdipDeletePath(clip_p);
        }
    }
    NAV.with_borrow(|n| {
        let here = if cur == crate::THIS_PC_KEY.to_lowercase() {
            n.iter().position(|it| it.path == Path::new(crate::THIS_PC_KEY))
        } else {
            n.iter().enumerate().filter(|(_, it)| !it.path.as_os_str().is_empty() && it.path != Path::new(crate::THIS_PC_KEY) && cur.starts_with(&it.path.to_string_lossy().to_lowercase())).max_by_key(|(_, it)| it.path.as_os_str().len()).map(|(i, _)| i)
        };
        let mut y = sc(12) - scroll;
        for (i, it) in n.iter().enumerate() {
            let hgt = nav_h(it);
            if y + hgt < card_r.top || y > card_r.bottom {
                y += hgt;
                continue;
            }
            if it.path.as_os_str().is_empty() {
                if i > 0 {
                    fill_alpha(dc, rc(card_r.left + sc(12), y + sc(5), card_r.right - sc(12), y + sc(6)), pal().text, 0, 24);
                }
                SelectObject(dc, f_head);
                text(dc, &it.title.to_uppercase(), rc(card_r.left + sc(14), y + sc(6), card_r.right - sc(10), y + sc(NAV_HEAD)), pal().dim, DT_LEFT);
                y += hgt;
                continue;
            }
            let r = rc(card_r.left + sc(8), y + sc(3), card_r.right - sc(8), y + hgt - sc(3));
            let (th, ta) = (hv(5000 + i as i32, hot == i as i32), hv(6000 + i as i32, here == Some(i)));
            let p = press_t(5000 + i as i32);
            if th.max(ta) > 0.01 || p > 0.0 {
                let bg = if ta > 0.01 || p > 0.0 {
                    mix(mix(pal().bg, pal().accent, 0.22 * ta), pal().accent, 0.3 * p)
                } else {
                    mix(pal().bg, pal().text, 0.06 * th)
                };
                let a = if glass == 0 { 255 } else if ta > 0.01 || p > 0.0 { (95.0 + 95.0 * ta.max(p)).round() as u8 } else { (68.0 * th).round() as u8 };
                fill_alpha(dc, r, bg, sc(10), a);
            }
            if ta > 0.01 { fill(dc, rc(r.left + sc(2), y + sc(9), r.left + sc(5), y + hgt - sc(9)), mix(pal().active, pal().accent, ta), sc(3)); }
            let ico_col = match it.glyph {
                "\u{E80F}" => 0x00FF_CD60,
                "\u{E7F4}" => 0x00FF_C24C,
                "\u{E896}" => 0x00F8_BD38,
                "\u{E8A5}" => 0x0024_BFFB,
                "\u{E91B}" => 0x0099_D334,
                "\u{E8D6}" => 0x00B6_72F4,
                "\u{E714}" => 0x00FA_8BA7,
                "\u{E718}" => 0x001E_B7F7,
                _ => mix(pal().dim, pal().accent, ta.max(0.5)),
            };
            let ibadge = rc(r.left + sc(10), (r.top + r.bottom) / 2 - sc(11), r.left + sc(30), (r.top + r.bottom) / 2 + sc(11));
            SelectObject(dc, f_glyph);
            text(dc, it.glyph, ibadge, ico_col, DT_CENTER);
            SelectObject(dc, f_txt);
            text(dc, &it.title, rc(ibadge.right + sc(8), r.top, r.right - sc(8), r.bottom), mix(pal().dim, pal().text, ta.max(th).max(0.55)), DT_LEFT);
            y += hgt;
        }
    });
    if !EX_G.get().is_null() {
        GdipResetClip(EX_G.get());
    }
    draw_vthumb(dc, rc(card_r.left, card_r.top, card_r.right, card_r.bottom), nav_total_h(), scroll, max_s, pal().bg, sc(24), sc(6), sc(3), sc(3), sc(3));
    present_alpha(wdc, 0, 0, cr.right, cr.bottom, dc, glass);
    SelectObject(dc, of);
    if BUSY.get() { SetTimer(hwnd, 4, 16, None); } else { KillTimer(hwnd, 4); }
    EndPaint(hwnd, &ps);
}

pub unsafe extern "system" fn nav_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_NCHITTEST && !crate::desk() && edge_hit(h, lp) { return HTTRANSPARENT as isize; }
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    match m {
        WM_PAINT => paint_nav(h),
        WM_ERASEBKGND => return 1,
        WM_TIMER if wp == 4 => { InvalidateRect(h, ptr::null(), 0); }
        WM_MOUSEMOVE => {
            let k = nav_hit(y).map_or(-1, |i| i as i32);
            if !TRACK_NAV.replace(true) {
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
            }
            if NAVHOT.replace(k) != k { InvalidateRect(h, ptr::null(), 0); }
        }
        WM_MOUSELEAVE => { TRACK_NAV.set(false); NAVHOT.set(-1); InvalidateRect(h, ptr::null(), 0); }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) as u16) as i16 as i32;
            let step = (-delta * sc(48)) / 120;
            let next = (NAVSCROLL.get() + step).clamp(0, nav_max_scroll(h));
            if NAVSCROLL.replace(next) != next { InvalidateRect(h, ptr::null(), 0); }
        }
        WM_SIZE => {
            let next = NAVSCROLL.get().clamp(0, nav_max_scroll(h));
            NAVSCROLL.set(next);
            InvalidateRect(h, ptr::null(), 0);
        }
        WM_LBUTTONDOWN => {
            if let Some(i) = nav_hit(y) {
                PRESS.set((5000 + i as i32, now()));
                InvalidateRect(h, ptr::null(), 0);
                PostMessageW(GetParent(h), WM_UI, 20, i as isize);
            }
        }
        WM_RBUTTONUP => {
            if let Some(p) = nav_hit(y).and_then(nav_path).filter(|p| pins().contains(p)) {
                let items = [MenuItem::new(1, "Unpin from Quick access", "\u{E77A}")];
                if popup_menu(h, &items) == Some(1) { toggle_pin(&p); }
            }
        }
        WM_CONTEXTMENU => return 0,
        _ => return DefWindowProcW(h, m, wp, lp),
    }
    0
}
