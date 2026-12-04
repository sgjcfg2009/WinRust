#![allow(unsafe_op_in_unsafe_fn)]
use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock},
};
use windows_numerics::{Matrix3x2, Vector2};
use windows::Win32::Graphics::{
    Direct2D::{
        Common::{
            D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
            D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT, D2D_SIZE_U,
        },
        D2D1CreateFactory, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
        D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_MULTI_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
        D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_RENDER_TARGET_PROPERTIES,
        D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
        D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1Bitmap, ID2D1BitmapBrush, ID2D1DCRenderTarget,
        ID2D1Factory, ID2D1PathGeometry,
    },
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::core::Result as WinResult;
use windows_sys::Win32::{
    Foundation::{CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HWND, POINT, RECT, SIZE},
    Graphics::{
        Dwm::{
            DwmFlush, DwmGetCompositionTimingInfo, DwmGetWindowAttribute, DwmSetWindowAttribute,
            DWMWA_CLOAK, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED, DWM_TIMING_INFO,
        },
        Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
            MonitorFromPoint, MonitorFromRect, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
            BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
            HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
        },
    },
    System::{
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        Threading::{
            CreateEventW, CreateWaitableTimerExW, GetCurrentProcess, GetCurrentThread, SetEvent,
            SetThreadPriority, SetWaitableTimer, SwitchToThread, WaitForSingleObject,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, THREAD_PRIORITY_HIGHEST,
        },
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetSystemMetrics, GetWindowLongPtrW,
        GetWindowPlacement, GetWindowRect, IsIconic, IsWindow,
        IsWindowVisible, SendMessageTimeoutW, SetForegroundWindow, ShowWindow, ShowWindowAsync,
        SystemParametersInfoW, UpdateLayeredWindow, ANIMATIONINFO, GWL_STYLE,
        SMTO_ABORTIFHUNG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SPI_GETANIMATION, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE,
        ULW_ALPHA, WINDOWPLACEMENT, WM_NULL, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, hdcblt: HDC, nflags: u32) -> i32;
}

const MIN_DURATION_MS: f64 = 260.0;
const MAX_DURATION_MS: f64 = 480.0;
const TILE_COUNT: usize = 35;
const MAX_CANVAS_PIXELS: i64 = 64 * 1024 * 1024;
const PW_RENDERFULLCONTENT: u32 = 2;
const TIMER_MODIFY_STATE: u32 = 0x0002;
const SYNCHRONIZE: u32 = 0x0010_0000;

#[derive(Clone, Copy)]
struct Geometry {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

struct SnapCache {
    hbmp: isize,
    bits: usize,
    w: i32,
    h: i32,
    rect: RECT,
}

struct SendFactory(ID2D1Factory);
unsafe impl Send for SendFactory {}
unsafe impl Sync for SendFactory {}

static SNAPSHOT_CACHE: Mutex<Option<HashMap<isize, SnapCache>>> = Mutex::new(None);
static ANIM_ACTIVE: Mutex<Option<HashSet<isize>>> = Mutex::new(None);
static D2D_FACTORY: OnceLock<Option<SendFactory>> = OnceLock::new();

fn d2d_factory() -> Option<&'static ID2D1Factory> {
    D2D_FACTORY
        .get_or_init(|| unsafe {
            let f: WinResult<ID2D1Factory> = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None);
            f.ok().map(SendFactory)
        })
        .as_ref()
        .map(|s| &s.0)
}

pub fn animations_enabled() -> bool {
    unsafe {
        let mut ai = ANIMATIONINFO {
            cbSize: size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: 0,
        };
        SystemParametersInfoW(SPI_GETANIMATION, ai.cbSize, &mut ai as *mut _ as *mut c_void, 0) != 0
            && ai.iMinAnimate != 0
    }
}

pub fn forget(hwnd: HWND) {
    let key = hwnd as isize;
    if let Ok(mut guard) = SNAPSHOT_CACHE.lock() {
        if let Some(map) = guard.as_mut() {
            if let Some(c) = map.remove(&key) {
                unsafe { DeleteObject(c.hbmp as _) };
            }
        }
    }
}

unsafe fn set_dwm_transitions(hwnd: HWND, enable: bool) {
    let disable: i32 = if enable { 0 } else { 1 };
    DwmSetWindowAttribute(
        hwnd,
        DWMWA_TRANSITIONS_FORCEDISABLED as u32,
        &disable as *const _ as *const c_void,
        size_of::<i32>() as u32,
    );
}

unsafe fn set_cloak(hwnd: HWND, cloak: bool) {
    let v: i32 = if cloak { 1 } else { 0 };
    DwmSetWindowAttribute(hwnd, DWMWA_CLOAK as u32, &v as *const _ as *const c_void, size_of::<i32>() as u32);
}

unsafe fn should_animate(hwnd: HWND) -> bool {
    if hwnd.is_null() || IsWindow(hwnd) == 0 {
        return false;
    }
    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
    if style & WS_CHILD != 0 {
        return false;
    }
    let mut r: RECT = zeroed();
    if IsIconic(hwnd) != 0 {
        let mut wp: WINDOWPLACEMENT = zeroed();
        wp.length = size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(hwnd, &mut wp) == 0 {
            return false;
        }
        r = wp.rcNormalPosition;
    } else if GetWindowRect(hwnd, &mut r) == 0 {
        return false;
    }
    (r.right - r.left) >= 40 && (r.bottom - r.top) >= 40
}

fn calculate_lamp_vertex_macos(tx: f32, ty: f32, p: f32, w: Geometry, i: Geometry) -> (f32, f32) {
    let split = 0.3_f32;
    let k = if p <= split { p / split } else { 1.0 };
    let j = if p > split { (p - split) / (1.0 - split) } else { 0.0 };

    let expand_height = i.y - w.y - w.height;
    let full_height = (i.y - w.y) - (expand_height * (1.0 - k));
    let height = full_height - (j * full_height);

    let y = ty * height;
    let x = tx * i.width
        + tx * (w.width - i.width) * (1.0 - j) * (1.0 - ty)
        + tx * (w.width - i.width) * (1.0 - k) * ty;

    let offset_x = (i.x - w.x) * (y / (full_height + 0.1)) * k + (i.x - w.x) * j;
    let offset_y = i.y - w.y - height - (expand_height * (1.0 - k));

    let effect_x = (((height - y) / full_height) * 2.0 * std::f32::consts::PI + std::f32::consts::PI).sin()
        * (w.x + w.width * tx - (i.x + i.width * tx))
        / 7.0
        * k;

    (w.x + x + offset_x + effect_x, w.y + y + offset_y)
}

fn calculate_lamp_vertex(tx: f32, ty: f32, p: f32, w: Geometry, i: Geometry) -> (f32, f32) {
    if i.y + i.height * 0.5 >= w.y + w.height * 0.5 {
        return calculate_lamp_vertex_macos(tx, ty, p, w, i);
    }
    let wm = Geometry { x: w.x, y: -(w.y + w.height), width: w.width, height: w.height };
    let im = Geometry { x: i.x, y: -(i.y + i.height), width: i.width, height: i.height };
    let (ox, ym) = calculate_lamp_vertex_macos(tx, 1.0 - ty, p, wm, im);
    (ox, -ym)
}

fn calculate_restore_vertex_macos(tx: f32, ty: f32, p: f32, w: Geometry, i: Geometry) -> (f32, f32) {
    let p = p.clamp(0.0, 1.0);
    let smooth = |v: f32| {
        let c = v.clamp(0.0, 1.0);
        c * c * (3.0 - 2.0 * c)
    };
    let p_s = smooth(p);
    let rise = smooth(p / 0.85);

    let top_y = i.y + (w.y - i.y) * rise;
    let bot_y = (i.y + i.height * 0.5) + ((w.y + w.height) - (i.y + i.height * 0.5)) * p_s;
    let py = top_y + (bot_y - top_y) * ty;

    let w_t = (p_s * (1.0 - 0.20 * ty * (1.0 - p))).clamp(0.0, 1.0);
    let cur_w = i.width + (w.width - i.width) * w_t;
    let cx_i = i.x + i.width * 0.5;
    let cx_w = w.x + w.width * 0.5;
    let cur_cx = cx_i + (cx_w - cx_i) * w_t;
    (cur_cx + (tx - 0.5) * cur_w, py)
}

fn calculate_restore_vertex(tx: f32, ty: f32, p: f32, w: Geometry, i: Geometry) -> (f32, f32) {
    if i.y + i.height * 0.5 >= w.y + w.height * 0.5 {
        return calculate_restore_vertex_macos(tx, ty, p, w, i);
    }
    let wm = Geometry { x: w.x, y: -(w.y + w.height), width: w.width, height: w.height };
    let im = Geometry { x: i.x, y: -(i.y + i.height), width: i.width, height: i.height };
    let (ox, ym) = calculate_restore_vertex_macos(tx, 1.0 - ty, p, wm, im);
    (ox, -ym)
}

unsafe fn monitor_union(win_rect: &RECT, h_dock_mon: HMONITOR) -> RECT {
    let mut wmi: MONITORINFO = zeroed();
    wmi.cbSize = size_of::<MONITORINFO>() as u32;
    let h_win_mon = MonitorFromRect(win_rect, MONITOR_DEFAULTTONEAREST);
    let win_mon = if !h_win_mon.is_null() && GetMonitorInfoW(h_win_mon, &mut wmi) != 0 {
        wmi.rcMonitor
    } else {
        *win_rect
    };

    let mut dmi: MONITORINFO = zeroed();
    dmi.cbSize = size_of::<MONITORINFO>() as u32;
    let dock_mon = if !h_dock_mon.is_null() && GetMonitorInfoW(h_dock_mon, &mut dmi) != 0 {
        dmi.rcMonitor
    } else {
        win_mon
    };

    RECT {
        left: win_mon.left.min(dock_mon.left),
        top: win_mon.top.min(dock_mon.top),
        right: win_mon.right.max(dock_mon.right),
        bottom: win_mon.bottom.max(dock_mon.bottom),
    }
}

fn clamp_canvas(
    left: &mut i32,
    top: &mut i32,
    right: &mut i32,
    bottom: &mut i32,
    win_rect: &RECT,
    dock_x: i32,
    mon_union: &RECT,
) {
    *left = (*left).max(mon_union.left).min(win_rect.left).min(dock_x - 16);
    *right = (*right).min(mon_union.right).max(win_rect.right).max(dock_x + 16);
    *top = (*top).max(mon_union.top).min(win_rect.top);
    *bottom = (*bottom).min(mon_union.bottom).max(win_rect.bottom);
}

unsafe fn clip_canvas_to_desktop(left: &mut i32, top: &mut i32, right: &mut i32, bottom: &mut i32) -> bool {
    let vs_l = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let vs_t = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let vs_w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    let vs_h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if vs_w > 0 && vs_h > 0 {
        *left = (*left).max(vs_l);
        *top = (*top).max(vs_t);
        *right = (*right).min(vs_l + vs_w);
        *bottom = (*bottom).min(vs_t + vs_h);
    }
    if *right <= *left || *bottom <= *top {
        return false;
    }
    (*right - *left) as i64 * (*bottom - *top) as i64 <= MAX_CANVAS_PIXELS
}

fn pt2f(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn bloat_point(p: Vector2, c: Vector2, amount: f32) -> Vector2 {
    let dx = p.X - c.X;
    let dy = p.Y - c.Y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.001 {
        return p;
    }
    pt2f(p.X + (dx / len) * amount, p.Y + (dy / len) * amount)
}

unsafe fn create_quad_geo(
    factory: &ID2D1Factory,
    p0: Vector2,
    p1: Vector2,
    p2: Vector2,
    p3: Vector2,
) -> Option<ID2D1PathGeometry> {
    let geo = factory.CreatePathGeometry().ok()?;
    let sink = geo.Open().ok()?;
    sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_FILLED);
    sink.AddLine(p1);
    sink.AddLine(p2);
    sink.AddLine(p3);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    let _ = sink.Close();
    Some(geo)
}

unsafe fn create_rounded_rect_geo(
    factory: &ID2D1Factory,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
) -> Option<ID2D1PathGeometry> {
    let w = r - l;
    let h = b - t;
    let rad = 12.0_f32.min(w.min(h) * 0.5);
    const K: f32 = 0.5523;
    let geo = factory.CreatePathGeometry().ok()?;
    let sink = geo.Open().ok()?;
    sink.BeginFigure(pt2f(l + rad, t), D2D1_FIGURE_BEGIN_FILLED);
    sink.AddLine(pt2f(r - rad, t));
    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
        point1: pt2f(r - rad + K * rad, t),
        point2: pt2f(r, t + rad - K * rad),
        point3: pt2f(r, t + rad),
    });
    sink.AddLine(pt2f(r, b - rad));
    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
        point1: pt2f(r, b - rad + K * rad),
        point2: pt2f(r - rad + K * rad, b),
        point3: pt2f(r - rad, b),
    });
    sink.AddLine(pt2f(l + rad, b));
    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
        point1: pt2f(l + rad - K * rad, b),
        point2: pt2f(l, b - rad + K * rad),
        point3: pt2f(l, b - rad),
    });
    sink.AddLine(pt2f(l, t + rad));
    sink.AddBezier(&D2D1_BEZIER_SEGMENT {
        point1: pt2f(l, t + rad - K * rad),
        point2: pt2f(l + rad - K * rad, t),
        point3: pt2f(l + rad, t),
    });
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    let _ = sink.Close();
    Some(geo)
}

struct AnimJob {
    hwnd: HWND,
    hbmp: HBITMAP,
    bits: *mut u32,
    target_rect: RECT,
    h_mon: HMONITOR,
    width: i32,
    height: i32,
    dock_rect: RECT,
    is_rising: bool,
    first_frame_event: HANDLE,
}

unsafe impl Send for AnimJob {}

unsafe fn capture_snapshot(hwnd: HWND, w: i32, h: i32, raw_w: i32, raw_h: i32, off_x: i32, off_y: i32, dst_bits: *mut u32) -> bool {
    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return false;
    }
    let temp_dc = CreateCompatibleDC(screen_dc);
    if temp_dc.is_null() {
        ReleaseDC(null_mut(), screen_dc);
        return false;
    }
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: raw_w,
        biHeight: -raw_h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..zeroed()
    };
    let mut temp_bits: *mut c_void = null_mut();
    let temp_bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut temp_bits, null_mut(), 0);
    if temp_bmp.is_null() || temp_bits.is_null() {
        if !temp_bmp.is_null() {
            DeleteObject(temp_bmp);
        }
        DeleteDC(temp_dc);
        ReleaseDC(null_mut(), screen_dc);
        return false;
    }
    let old_bmp = SelectObject(temp_dc, temp_bmp);
    PrintWindow(hwnd, temp_dc, PW_RENDERFULLCONTENT);
    windows_sys::Win32::Graphics::Gdi::GdiFlush();

    let src = std::slice::from_raw_parts(temp_bits as *const u32, (raw_w * raw_h) as usize);
    let dst = std::slice::from_raw_parts_mut(dst_bits, (w * h) as usize);
    let mut in_bounds = 0usize;
    let mut zero_alpha = 0usize;
    for y in 0..h {
        for x in 0..w {
            let sx = x + off_x;
            let sy = y + off_y;
            let di = (y * w + x) as usize;
            if sx >= 0 && sx < raw_w && sy >= 0 && sy < raw_h {
                let p = src[(sy * raw_w + sx) as usize];
                let a = (p >> 24) & 0xFF;
                in_bounds += 1;
                if a == 0 {
                    zero_alpha += 1;
                    dst[di] = 0;
                } else {
                    dst[di] = p;
                }
            } else {
                dst[di] = 0;
            }
        }
    }
    if in_bounds > 0 && zero_alpha * 2 > in_bounds {
        for y in 0..h {
            for x in 0..w {
                let sx = x + off_x;
                let sy = y + off_y;
                if sx >= 0 && sx < raw_w && sy >= 0 && sy < raw_h {
                    let p = src[(sy * raw_w + sx) as usize];
                    if (p >> 24) == 0 {
                        dst[(y * w + x) as usize] = 0xFF00_0000 | (p & 0x00FF_FFFF);
                    }
                }
            }
        }
    }

    SelectObject(temp_dc, old_bmp);
    DeleteObject(temp_bmp);
    DeleteDC(temp_dc);
    ReleaseDC(null_mut(), screen_dc);
    true
}

unsafe fn run_genie_thread(job: AnimJob) {
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST as i32);

    let w_geom = Geometry {
        x: job.target_rect.left as f32,
        y: job.target_rect.top as f32,
        width: job.width as f32,
        height: job.height as f32,
    };

    let dock_x = (job.dock_rect.left + job.dock_rect.right) / 2;
    let dock_h = (job.dock_rect.bottom - job.dock_rect.top).max(22) as f32;
    let i_geom = Geometry {
        x: dock_x as f32 - 11.0,
        y: job.dock_rect.top as f32,
        width: 22.0,
        height: dock_h,
    };

    let sway = (job.target_rect.left as f32 - i_geom.x)
        .abs()
        .max((job.target_rect.right as f32 - (i_geom.x + i_geom.width)).abs())
        / 7.0;
    let pad_x = ((job.width as f32 * 0.5).max(sway) + 1.0) as i32;

    let mut b_left = job.target_rect.left.min(dock_x) - pad_x;
    let mut b_right = job.target_rect.right.max(dock_x) + pad_x;
    let mut b_top = (w_geom.y.min(i_geom.y)) as i32;
    let mut b_bottom = (w_geom.y + w_geom.height).max(i_geom.y + i_geom.height) as i32;

    let mon_union = monitor_union(&job.target_rect, job.h_mon);
    clamp_canvas(&mut b_left, &mut b_top, &mut b_right, &mut b_bottom, &job.target_rect, dock_x, &mon_union);
    let gdi_ok = clip_canvas_to_desktop(&mut b_left, &mut b_top, &mut b_right, &mut b_bottom);

    let v_left = b_left;
    let v_top = b_top;
    let v_width = (b_right - b_left).max(1);
    let v_height = (b_bottom - b_top).max(1);

    let mut screen_dc: HDC = null_mut();
    let mut mem_dc: HDC = null_mut();
    let mut target_bmp: HBITMAP = null_mut();
    let mut old_bmp: HBITMAP = null_mut();
    let mut ghost: HWND = null_mut();
    let mut target_bits: *mut c_void = null_mut();

    let static_cls: [u16; 7] = [b'S' as u16, b'T' as u16, b'A' as u16, b'T' as u16, b'I' as u16, b'C' as u16, 0];
    if gdi_ok {
        screen_dc = GetDC(null_mut());
        if !screen_dc.is_null() {
            mem_dc = CreateCompatibleDC(screen_dc);
        }
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: v_width,
            biHeight: -v_height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        if !mem_dc.is_null() {
            target_bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut target_bits, null_mut(), 0);
        }
        if !target_bmp.is_null() {
            old_bmp = SelectObject(mem_dc, target_bmp) as HBITMAP;
        }
        ghost = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            static_cls.as_ptr(),
            null(),
            WS_POPUP,
            v_left,
            v_top,
            v_width,
            v_height,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
    }

    let canvas_ready = gdi_ok
        && !screen_dc.is_null()
        && !mem_dc.is_null()
        && !target_bmp.is_null()
        && !target_bits.is_null()
        && !old_bmp.is_null()
        && !ghost.is_null();

    let mut rt_opt: Option<ID2D1DCRenderTarget> = None;
    let mut snap_bmp_opt: Option<ID2D1Bitmap> = None;
    let mut bmp_brush_opt: Option<ID2D1BitmapBrush> = None;

    if canvas_ready {
        if let Some(factory) = d2d_factory() {
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 0.0,
                dpiY: 0.0,
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            if let Ok(rt) = factory.CreateDCRenderTarget(&rt_props) {
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                let bmp_props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                if let Ok(sb) = rt.CreateBitmap(
                    D2D_SIZE_U {
                        width: job.width as u32,
                        height: job.height as u32,
                    },
                    Some(job.bits as *const c_void),
                    (job.width * 4) as u32,
                    &bmp_props,
                ) {
                    let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    };
                    if let Ok(br) = rt.CreateBitmapBrush(Some(&sb), Some(&brush_props), None) {
                        bmp_brush_opt = Some(br);
                        snap_bmp_opt = Some(sb);
                        rt_opt = Some(rt);
                    }
                }
            }
        }
    }

    if let (Some(factory), Some(rt), Some(bmp_brush)) = (d2d_factory(), rt_opt.as_ref(), bmp_brush_opt.as_ref()) {
        let mut qpc_freq = 0i64;
        let mut qpc_start = 0i64;
        QueryPerformanceFrequency(&mut qpc_freq);
        QueryPerformanceCounter(&mut qpc_start);

        let mon_h = (mon_union.bottom - mon_union.top).max(720) as f32;
        let win_cx = w_geom.x + w_geom.width * 0.5;
        let win_cy = w_geom.y + w_geom.height * 0.5;
        let dist = (win_cx - dock_x as f32).hypot(win_cy - i_geom.y);
        let anim_dur = (MIN_DURATION_MS + (dist / mon_h).clamp(0.0, 1.2) as f64 * 180.0)
            .clamp(MIN_DURATION_MS, MAX_DURATION_MS);

        let mut frame_interval_ms = 1000.0 / 240.0;
        let mut ti: DWM_TIMING_INFO = zeroed();
        ti.cbSize = size_of::<DWM_TIMING_INFO>() as u32;
        if DwmGetCompositionTimingInfo(null_mut(), &mut ti) == 0 && ti.rateRefresh.uiDenominator != 0 {
            let hz = ti.rateRefresh.uiNumerator as f64 / ti.rateRefresh.uiDenominator as f64;
            frame_interval_ms = 1000.0 / (hz * 2.0);
        }

        let mut frame_timer = CreateWaitableTimerExW(
            null(),
            null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_MODIFY_STATE | SYNCHRONIZE,
        );
        if frame_timer.is_null() {
            frame_timer = CreateWaitableTimerExW(null(), null(), 0, TIMER_MODIFY_STATE | SYNCHRONIZE);
        }

        let mut grid = vec![vec![pt2f(0.0, 0.0); TILE_COUNT + 1]; TILE_COUNT + 1];
        let mut cached_outline: Option<ID2D1PathGeometry> = None;
        let (mut c_l, mut c_r, mut c_t, mut c_b) = (-1e9_f32, -1e9_f32, -1e9_f32, -1e9_f32);
        let mut first_frame = true;
        let mut restored_under = false;
        let bind_rect = windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: v_width,
            bottom: v_height,
        };

        loop {
            let mut qpc_now = 0i64;
            QueryPerformanceCounter(&mut qpc_now);
            let qpc_frame_start = qpc_now;
            let elapsed_ms = (qpc_now - qpc_start) as f64 * 1000.0 / qpc_freq.max(1) as f64;
            let last_frame = elapsed_ms >= anim_dur;

            let raw_p = (elapsed_ms / anim_dur).min(1.0) as f32;
            let t = raw_p * raw_p * (3.0 - 2.0 * raw_p);

            let _ = rt.BindDC(windows::Win32::Graphics::Gdi::HDC(mem_dc as *mut _), &bind_rect);
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);

            for y in 0..=TILE_COUNT {
                for x in 0..=TILE_COUNT {
                    let tx = x as f32 / TILE_COUNT as f32;
                    let ty = y as f32 / TILE_COUNT as f32;
                    let (px, py) = if job.is_rising {
                        calculate_restore_vertex(tx, ty, t, w_geom, i_geom)
                    } else {
                        calculate_lamp_vertex(tx, ty, t, w_geom, i_geom)
                    };
                    grid[y][x] = pt2f(px - v_left as f32, py - v_top as f32);
                }
            }

            let mut left = grid[0][0].X;
            let mut right = grid[0][0].X;
            let mut top = grid[0][0].Y;
            let mut bottom = grid[0][0].Y;
            for row in &grid {
                for pt in row {
                    left = left.min(pt.X);
                    right = right.max(pt.X);
                    top = top.min(pt.Y);
                    bottom = bottom.max(pt.Y);
                }
            }

            let degenerate = (right - left) < 2.0 || (bottom - top) < 2.0;
            let need_rebuild = cached_outline.is_none()
                || (left - c_l).abs() > 0.5
                || (right - c_r).abs() > 0.5
                || (top - c_t).abs() > 0.5
                || (bottom - c_b).abs() > 0.5;
            if need_rebuild {
                c_l = left;
                c_r = right;
                c_t = top;
                c_b = bottom;
                cached_outline = create_rounded_rect_geo(factory, left, top, right, bottom);
            }

            if let Some(outline) = cached_outline.as_ref() {
                let lp = D2D1_LAYER_PARAMETERS {
                    contentBounds: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                        left: -1e6,
                        top: -1e6,
                        right: 1e6,
                        bottom: 1e6,
                    },
                    geometricMask: core::mem::ManuallyDrop::new(Some(outline.clone().into())),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: core::mem::ManuallyDrop::new(None),
                    layerOptions: D2D1_LAYER_OPTIONS_NONE,
                };
                rt.PushLayer(&lp, None);
                let _ = core::mem::ManuallyDrop::into_inner(lp.geometricMask);

                let sw = w_geom.width / TILE_COUNT as f32;
                let sh = w_geom.height / TILE_COUNT as f32;
                for y in 0..TILE_COUNT {
                    for x in 0..TILE_COUNT {
                        let p1 = grid[y][x];
                        let p2 = grid[y][x + 1];
                        let p3 = grid[y + 1][x];
                        let p4 = grid[y + 1][x + 1];
                        let c = pt2f((p1.X + p2.X + p3.X + p4.X) * 0.25, (p1.Y + p2.Y + p3.Y + p4.Y) * 0.25);
                        let qw = (p2.X - p1.X).abs().max((p4.X - p3.X).abs());
                        let qh = (p3.Y - p1.Y).abs().max((p4.Y - p2.Y).abs());
                        let bloat = (qw.min(qh) * 0.05).clamp(0.25, 0.50);
                        if let Some(quad) = create_quad_geo(
                            factory,
                            bloat_point(p1, c, bloat),
                            bloat_point(p2, c, bloat),
                            bloat_point(p4, c, bloat),
                            bloat_point(p3, c, bloat),
                        ) {
                            let sx = (x as f32 / TILE_COUNT as f32) * w_geom.width;
                            let sy = (y as f32 / TILE_COUNT as f32) * w_geom.height;
                            let m11 = (p2.X - p1.X) / sw;
                            let m12 = (p2.Y - p1.Y) / sw;
                            let m21 = (p3.X - p1.X) / sh;
                            let m22 = (p3.Y - p1.Y) / sh;
                            let m31 = p1.X - sx * m11 - sy * m21;
                            let m32 = p1.Y - sx * m12 - sy * m22;
                            bmp_brush.SetTransform(&Matrix3x2 {
                                M11: m11,
                                M12: m12,
                                M21: m21,
                                M22: m22,
                                M31: m31,
                                M32: m32,
                            });
                            rt.FillGeometry(&quad, bmp_brush, None);
                        }
                    }
                }
                rt.PopLayer();
            }
            let _ = rt.EndDraw(None, None);

            if !degenerate {
                let pt_dst = POINT { x: v_left, y: v_top };
                let sz = SIZE { cx: v_width, cy: v_height };
                let pt_src = POINT { x: 0, y: 0 };
                let bf = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                UpdateLayeredWindow(ghost, screen_dc, &pt_dst, &sz, mem_dc, &pt_src, 0, &bf, ULW_ALPHA);
                if first_frame {
                    ShowWindow(ghost, SW_SHOWNOACTIVATE);
                }
            }

            if last_frame {
                break;
            }
            if job.is_rising && !restored_under && raw_p >= 0.78 && IsWindow(job.hwnd) != 0 && IsIconic(job.hwnd) != 0 {
                restored_under = true;
                set_dwm_transitions(job.hwnd, false);
                ShowWindowAsync(job.hwnd, SW_RESTORE);
            }
            if first_frame && !degenerate {
                let _ = DwmFlush();
                first_frame = false;
                if !job.first_frame_event.is_null() {
                    SetEvent(job.first_frame_event);
                }
            }

            if !frame_timer.is_null() {
                let mut qpc_after = 0i64;
                QueryPerformanceCounter(&mut qpc_after);
                let spent_ms = (qpc_after - qpc_frame_start) as f64 * 1000.0 / qpc_freq.max(1) as f64;
                let wait_ms = frame_interval_ms - spent_ms;
                if wait_ms > 0.1 {
                    let due = -(wait_ms * 10000.0) as i64;
                    SetWaitableTimer(frame_timer, &due, 0, None, null(), 0);
                    WaitForSingleObject(frame_timer, 100);
                } else {
                    SwitchToThread();
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        if !frame_timer.is_null() {
            CloseHandle(frame_timer);
        }
    }

    drop(bmp_brush_opt);
    drop(snap_bmp_opt);
    drop(rt_opt);

    if IsWindow(job.hwnd) != 0 {
        if job.is_rising {
            if IsIconic(job.hwnd) != 0 {
                set_dwm_transitions(job.hwnd, false);
                ShowWindowAsync(job.hwnd, SW_RESTORE);
            }
            let mut res = 0usize;
            SendMessageTimeoutW(job.hwnd, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 120, &mut res);
            set_cloak(job.hwnd, false);
            SetForegroundWindow(job.hwnd);
            let _ = DwmFlush();
            let _ = DwmFlush();
        } else if IsWindowVisible(job.hwnd) != 0 && IsIconic(job.hwnd) == 0 {
            set_cloak(job.hwnd, false);
        }
        set_dwm_transitions(job.hwnd, true);
    }
    if !mem_dc.is_null() {
        if !old_bmp.is_null() {
            SelectObject(mem_dc, old_bmp);
        }
        DeleteDC(mem_dc);
    }
    if !target_bmp.is_null() {
        DeleteObject(target_bmp);
    }
    DeleteObject(job.hbmp);
    if !screen_dc.is_null() {
        ReleaseDC(null_mut(), screen_dc);
    }
    if !ghost.is_null() {
        DestroyWindow(ghost);
    }
    if !job.first_frame_event.is_null() {
        SetEvent(job.first_frame_event);
        CloseHandle(job.first_frame_event);
    }

    if let Ok(mut guard) = ANIM_ACTIVE.lock() {
        if let Some(set) = guard.as_mut() {
            set.remove(&(job.hwnd as isize));
        }
    }
}

unsafe fn start_anim(hwnd: HWND, dock_rect: RECT, rising: bool) -> bool {
    // Sweep closed windows from snapshot cache
    if let Ok(mut guard) = SNAPSHOT_CACHE.lock() {
        if let Some(map) = guard.as_mut() {
            map.retain(|&h, c| {
                if IsWindow(h as HWND) == 0 {
                    DeleteObject(c.hbmp as _);
                    false
                } else {
                    true
                }
            });
        }
    }

    let key = hwnd as isize;
    let cached = if rising {
        SNAPSHOT_CACHE.lock().ok().and_then(|mut g| g.as_mut().and_then(|m| m.remove(&key)))
    } else {
        None
    };

    let (rect, w, h, raw_w, raw_h, off_x, off_y) = if let Some(ref c) = cached {
        (c.rect, c.w, c.h, c.w, c.h, 0, 0)
    } else {
        let mut win_rect: RECT = zeroed();
        if GetWindowRect(hwnd, &mut win_rect) == 0 {
            return false;
        }
        let mut rect = win_rect;
        let mut ext_rect: RECT = zeroed();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut ext_rect as *mut _ as *mut c_void,
            size_of::<RECT>() as u32,
        ) == 0
        {
            rect = ext_rect;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        let raw_w = win_rect.right - win_rect.left;
        let raw_h = win_rect.bottom - win_rect.top;
        let off_x = rect.left - win_rect.left;
        let off_y = rect.top - win_rect.top;
        (rect, w, h, raw_w, raw_h, off_x, off_y)
    };

    if w <= 0
        || h <= 0
        || raw_w <= 0
        || raw_h <= 0
        || (w as i64 * h as i64) > MAX_CANVAS_PIXELS
        || (raw_w as i64 * raw_h as i64) > MAX_CANVAS_PIXELS
    {
        if let Some(c) = cached {
            DeleteObject(c.hbmp as _);
        }
        return false;
    }

    {
        let mut guard = ANIM_ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let set = guard.get_or_insert_with(HashSet::new);
        if !set.insert(key) {
            if let Some(c) = cached {
                DeleteObject(c.hbmp as _);
            }
            return false;
        }
    }

    let bail = |key: isize| {
        if let Ok(mut guard) = ANIM_ACTIVE.lock() {
            if let Some(set) = guard.as_mut() {
                set.remove(&key);
            }
        }
    };

    let screen_dc = GetDC(null_mut());
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..zeroed()
    };
    let mut bits: *mut c_void = null_mut();
    let hbmp = if !screen_dc.is_null() {
        CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0)
    } else {
        null_mut()
    };
    if hbmp.is_null() || bits.is_null() {
        if let Some(c) = cached {
            DeleteObject(c.hbmp as _);
        }
        if !hbmp.is_null() {
            DeleteObject(hbmp);
        }
        if !screen_dc.is_null() {
            ReleaseDC(null_mut(), screen_dc);
        }
        bail(key);
        return false;
    }

    if rising {
        if let Some(c) = cached {
            std::ptr::copy_nonoverlapping(c.bits as *const u32, bits as *mut u32, (w * h) as usize);
            DeleteObject(c.hbmp as _);
        } else if !capture_snapshot(hwnd, w, h, raw_w, raw_h, off_x, off_y, bits as *mut u32) {
            DeleteObject(hbmp);
            ReleaseDC(null_mut(), screen_dc);
            bail(key);
            return false;
        }
    } else {
        if !capture_snapshot(hwnd, w, h, raw_w, raw_h, off_x, off_y, bits as *mut u32) {
            DeleteObject(hbmp);
            ReleaseDC(null_mut(), screen_dc);
            bail(key);
            return false;
        }
        let mut cache_bits: *mut c_void = null_mut();
        let cache_bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut cache_bits, null_mut(), 0);
        if !cache_bmp.is_null() && !cache_bits.is_null() {
            std::ptr::copy_nonoverlapping(bits as *const u32, cache_bits as *mut u32, (w * h) as usize);
            if let Ok(mut guard) = SNAPSHOT_CACHE.lock() {
                let map = guard.get_or_insert_with(HashMap::new);
                if let Some(old) = map.insert(
                    key,
                    SnapCache {
                        hbmp: cache_bmp as isize,
                        bits: cache_bits as usize,
                        w,
                        h,
                        rect,
                    },
                ) {
                    DeleteObject(old.hbmp as _);
                }
            }
        } else if !cache_bmp.is_null() {
            DeleteObject(cache_bmp);
        }
    }
    ReleaseDC(null_mut(), screen_dc);

    let h_mon = MonitorFromPoint(
        POINT {
            x: (dock_rect.left + dock_rect.right) / 2,
            y: (dock_rect.top + dock_rect.bottom) / 2,
        },
        MONITOR_DEFAULTTOPRIMARY,
    );

    let mut first_shown: HANDLE = null_mut();
    let mut thread_first_event: HANDLE = null_mut();
    if !rising {
        first_shown = CreateEventW(null(), 1, 0, null());
        if !first_shown.is_null() {
            if DuplicateHandle(
                GetCurrentProcess(),
                first_shown,
                GetCurrentProcess(),
                &mut thread_first_event,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            ) == 0
            {
                thread_first_event = null_mut();
            }
        }
    }

    let job = AnimJob {
        hwnd,
        hbmp,
        bits: bits as *mut u32,
        target_rect: rect,
        h_mon,
        width: w,
        height: h,
        dock_rect,
        is_rising: rising,
        first_frame_event: thread_first_event,
    };

    std::thread::spawn(move || run_genie_thread(job));

    if !first_shown.is_null() {
        if !thread_first_event.is_null() {
            WaitForSingleObject(first_shown, 200);
        }
        CloseHandle(first_shown);
    }
    true
}

pub fn is_animating(hwnd: HWND) -> bool {
    ANIM_ACTIVE
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|s| s.contains(&(hwnd as isize))))
}

pub unsafe fn minimize(hwnd: HWND, dock_rect: RECT) {
    if is_animating(hwnd) {
        return;
    }
    if !animations_enabled() || !should_animate(hwnd) || IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
        ShowWindowAsync(hwnd, SW_MINIMIZE);
        return;
    }
    set_dwm_transitions(hwnd, false);
    if !start_anim(hwnd, dock_rect, false) {
        set_dwm_transitions(hwnd, true);
    }
    ShowWindowAsync(hwnd, SW_MINIMIZE);
}

pub unsafe fn restore(hwnd: HWND, dock_rect: RECT) {
    if is_animating(hwnd) {
        return;
    }
    if !animations_enabled() || !should_animate(hwnd) || IsIconic(hwnd) == 0 {
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        return;
    }
    let has_cache = SNAPSHOT_CACHE
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|m| m.contains_key(&(hwnd as isize))));
    if has_cache && start_anim(hwnd, dock_rect, true) {
        return;
    }
    set_dwm_transitions(hwnd, false);
    set_cloak(hwnd, true);
    ShowWindowAsync(hwnd, SW_RESTORE);
    let h_raw = hwnd as isize;
    std::thread::spawn(move || {
        let hw = h_raw as HWND;
        let mut res = 0usize;
        SendMessageTimeoutW(hw, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 150, &mut res);
        if IsWindow(hw) == 0 || !start_anim(hw, dock_rect, true) {
            if IsWindow(hw) != 0 {
                set_cloak(hw, false);
                set_dwm_transitions(hw, true);
            }
        }
    });
}

pub unsafe fn close(hwnd: HWND, dock_rect: RECT) {
    if !animations_enabled() || !should_animate(hwnd) || IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
        return;
    }
    set_dwm_transitions(hwnd, false);
    if start_anim(hwnd, dock_rect, false) {
        set_cloak(hwnd, true);
    } else {
        set_dwm_transitions(hwnd, true);
    }
}
