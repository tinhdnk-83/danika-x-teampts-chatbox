#![cfg(target_os = "windows")]

use image::GenericImageView;
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicIsize, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use windows_sys::Win32::{
    Foundation::{ HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
    Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA,
        AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        HiDpi::GetDpiForSystem,
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
        WindowsAndMessaging::*,
    },
};

const WM_BUBBLE_REPAINT: u32 = WM_USER + 101;
const WM_BUBBLE_SHOW: u32 = WM_USER + 102;
const WM_BUBBLE_HIDE: u32 = WM_USER + 103;
const WM_BUBBLE_SETPOS: u32 = WM_USER + 104;

const IDM_OPEN_CHAT: usize = 2001;
const IDM_OPEN_ZALO: usize = 2002;
const IDM_QUIT_KEEP: usize = 2003;
const IDM_QUIT_ALL: usize = 2004;

#[derive(Clone)]
pub struct DecodedAvatar {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone)]
pub enum BubbleAction {
    Click,
    Close,
    DragEnd { x_dip: f64, y_dip: f64 },
    MenuAction(&'static str),
}

struct BubbleVisualState {
    status: String,      // "connected" | "connecting" | ...
    unread: u64,         // badge count
    initial: char,       // fallback initial
    avatar_url: String,
    avatar: Option<Arc<DecodedAvatar>>,
    hovered: bool,
    hover_close: bool,
    ping_glow: bool,
    visible_wanted: bool,
    pos_px: (i32, i32),
    size_px: i32,
    dpi_scale: f64,
    work_areas_px: Vec<(i32, i32, i32, i32)>,
}

struct DragTracker {
    active: bool,
    moved: bool,
    start_cursor: POINT,
    start_win: (i32, i32),
}

struct GlobalBubble {
    hwnd: AtomicIsize,
    state: Mutex<BubbleVisualState>,
    drag: Mutex<DragTracker>,
    avatar_cache: Mutex<HashMap<String, Arc<DecodedAvatar>>>,
    callback: Box<dyn Fn(BubbleAction) + Send + Sync>,
}

static GLOBAL_BUBBLE: OnceLock<Arc<GlobalBubble>> = OnceLock::new();

pub fn init_native_bubble<F>(initial_pos_dip: (f64, f64), work_areas_px: Vec<(i32, i32, i32, i32)>, cb: F)
where
    F: Fn(BubbleAction) + Send + Sync + 'static,
{
    if GLOBAL_BUBBLE.get().is_some() {
        return;
    }
    let dpi = unsafe { GetDpiForSystem() };
    let scale = if dpi > 0 { dpi as f64 / 96.0 } else { 1.0 };
    let size_px = (66.0 * scale).round() as i32;
    let init_px = (
        (initial_pos_dip.0 * scale).round() as i32,
        (initial_pos_dip.1 * scale).round() as i32,
    );

    let gb = Arc::new(GlobalBubble {
        hwnd: AtomicIsize::new(0),
        state: Mutex::new(BubbleVisualState {
            status: "connecting".into(),
            unread: 0,
            initial: 'D',
            avatar_url: String::new(),
            avatar: None,
            hovered: false,
            hover_close: false,
            ping_glow: false,
            visible_wanted: false,
            pos_px: init_px,
            size_px,
            dpi_scale: scale,
            work_areas_px,
        }),
        drag: Mutex::new(DragTracker {
            active: false,
            moved: false,
            start_cursor: POINT { x: 0, y: 0 },
            start_win: init_px,
        }),
        avatar_cache: Mutex::new(HashMap::new()),
        callback: Box::new(cb),
    });
    let _ = GLOBAL_BUBBLE.set(Arc::clone(&gb));

    std::thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(null());
        let cls_name: Vec<u16> = "DanikaNativeBubbleWnd\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(bubble_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_HAND),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let (ix, iy, sz) = {
            let st = gb.state.lock().unwrap();
            (st.pos_px.0, st.pos_px.1, st.size_px)
        };

        let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(
            ex_style,
            cls_name.as_ptr(),
            cls_name.as_ptr(),
            WS_POPUP,
            ix,
            iy,
            sz,
            sz,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        gb.hwnd.store(hwnd as isize, Ordering::SeqCst);
        paint_layered_bubble(hwnd, &gb);

        let should_show = gb.state.lock().unwrap().visible_wanted;
        if should_show {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

pub fn set_bubble_visible(visible: bool, work_areas_px: Vec<(i32, i32, i32, i32)>) {
    let Some(gb) = GLOBAL_BUBBLE.get() else { return };
    {
        let mut st = gb.state.lock().unwrap();
        st.visible_wanted = visible;
        if !work_areas_px.is_empty() {
            st.work_areas_px = work_areas_px;
        }
    }
    let h = gb.hwnd.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            PostMessageW(
                h as HWND,
                if visible { WM_BUBBLE_SHOW } else { WM_BUBBLE_HIDE },
                0,
                0,
            );
        }
    }
}

pub fn reset_bubble_position(default_dip: (f64, f64)) {
    let Some(gb) = GLOBAL_BUBBLE.get() else { return };
    {
        let mut st = gb.state.lock().unwrap();
        st.pos_px = (
            (default_dip.0 * st.dpi_scale).round() as i32,
            (default_dip.1 * st.dpi_scale).round() as i32,
        );
        st.visible_wanted = true;
    }
    let h = gb.hwnd.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_BUBBLE_SETPOS, 0, 0);
            PostMessageW(h as HWND, WM_BUBBLE_SHOW, 0, 0);
        }
    }
}

pub fn get_bubble_rect_dip() -> Option<(f64, f64, f64)> {
    let gb = GLOBAL_BUBBLE.get()?;
    let st = gb.state.lock().ok()?;
    Some((
        st.pos_px.0 as f64 / st.dpi_scale,
        st.pos_px.1 as f64 / st.dpi_scale,
        66.0,
    ))
}

pub fn update_bubble_state(status: Option<&str>, unread: Option<u64>, name: Option<&str>, avatar_url: Option<&str>, ping: bool) {
    let Some(gb) = GLOBAL_BUBBLE.get() else { return };
    let mut need_fetch: Option<String> = None;
    {
        let mut st = gb.state.lock().unwrap();
        if let Some(s) = status {
            st.status = s.to_string();
        }
        if let Some(u) = unread {
            st.unread = u;
        }
        if let Some(n) = name {
            let ch = n.trim().chars().next().unwrap_or('D').to_ascii_uppercase();
            st.initial = if ch.is_ascii_alphanumeric() { ch } else { 'D' };
        }
        if let Some(url) = avatar_url {
            if url != st.avatar_url {
                st.avatar_url = url.to_string();
                if url.is_empty() {
                    st.avatar = None;
                } else if let Some(cached) = gb.avatar_cache.lock().unwrap().get(url).cloned() {
                    st.avatar = Some(cached);
                } else {
                    need_fetch = Some(url.to_string());
                }
            }
        }
        if ping {
            st.ping_glow = true;
        }
    }

    request_repaint(gb);

    if ping {
        let gb_ping = Arc::clone(gb);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            gb_ping.state.lock().unwrap().ping_glow = false;
            request_repaint(&gb_ping);
        });
    }

    if let Some(url) = need_fetch {
        let gb_av = Arc::clone(gb);
        tokio::spawn(async move {
            if let Ok(resp) = reqwest::get(&url).await {
                if let Ok(bytes) = resp.bytes().await {
                    if let Ok(img) = image::load_from_memory(&bytes) {
                        let thumb = img.resize_to_fill(128, 128, image::imageops::FilterType::Triangle);
                        let rgba = thumb.to_rgba8();
                        let (w, h) = thumb.dimensions();
                        let dec = Arc::new(DecodedAvatar {
                            w,
                            h,
                            rgba: rgba.into_raw(),
                        });
                        {
                            let mut cache = gb_av.avatar_cache.lock().unwrap();
                            if cache.len() >= 20 {
                                cache.clear();
                            }
                            cache.insert(url.clone(), Arc::clone(&dec));
                        }
                        let mut st = gb_av.state.lock().unwrap();
                        if st.avatar_url == url {
                            st.avatar = Some(dec);
                        }
                        drop(st);
                        request_repaint(&gb_av);
                    }
                }
            }
        });
    }
}

fn request_repaint(gb: &GlobalBubble) {
    let h = gb.hwnd.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_BUBBLE_REPAINT, 0, 0);
        }
    }
}

fn is_in_close_btn(x_px: i32, y_px: i32, size_px: i32) -> bool {
    let k = 84.0 / size_px as f64;
    let dx = (x_px as f64 * k) - 15.0;
    let dy = (y_px as f64 * k) - 17.0;
    dx * dx + dy * dy <= 12.0 * 12.0
}

unsafe extern "system" fn bubble_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(gb) = GLOBAL_BUBBLE.get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };

    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_BUBBLE_REPAINT => {
            paint_layered_bubble(hwnd, gb);
            0
        }
        WM_BUBBLE_SETPOS => {
            let (x, y) = gb.state.lock().unwrap().pos_px;
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE,
            );
            paint_layered_bubble(hwnd, gb);
            0
        }
        WM_BUBBLE_SHOW => {
            snap_and_clamp_px(hwnd, gb, false);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            paint_layered_bubble(hwnd, gb);
            0
        }
        WM_BUBBLE_HIDE => {
            ShowWindow(hwnd, SW_HIDE);
            0
        }
        WM_MOUSEMOVE => {
            let lx = (lparam & 0xffff) as i16 as i32;
            let ly = ((lparam >> 16) & 0xffff) as i16 as i32;
            let is_dragging = {
                let mut d = gb.drag.lock().unwrap();
                if d.active {
                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    let dx = pt.x - d.start_cursor.x;
                    let dy = pt.y - d.start_cursor.y;
                    if !d.moved && (dx.abs() + dy.abs()) >= 5 {
                        d.moved = true;
                    }
                    if d.moved {
                        let nx = d.start_win.0 + dx;
                        let ny = d.start_win.1 + dy;
                        gb.state.lock().unwrap().pos_px = (nx, ny);
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    true
                } else {
                    false
                }
            };
            if !is_dragging {
                let mut changed = false;
                {
                    let mut st = gb.state.lock().unwrap();
                    if !st.hovered {
                        st.hovered = true;
                        changed = true;
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        TrackMouseEvent(&mut tme);
                    }
                    let over_x = is_in_close_btn(lx, ly, st.size_px);
                    if over_x != st.hover_close {
                        st.hover_close = over_x;
                        changed = true;
                    }
                }
                if changed {
                    paint_layered_bubble(hwnd, gb);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut changed = false;
            {
                let mut st = gb.state.lock().unwrap();
                if st.hovered || st.hover_close {
                    st.hovered = false;
                    st.hover_close = false;
                    changed = true;
                }
            }
            if changed {
                paint_layered_bubble(hwnd, gb);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let lx = (lparam & 0xffff) as i16 as i32;
            let ly = ((lparam >> 16) & 0xffff) as i16 as i32;
            let sz = gb.state.lock().unwrap().size_px;
            if is_in_close_btn(lx, ly, sz) {
                (gb.callback)(BubbleAction::Close);
                return 0;
            }
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let cur_pos = gb.state.lock().unwrap().pos_px;
            {
                let mut d = gb.drag.lock().unwrap();
                d.active = true;
                d.moved = false;
                d.start_cursor = pt;
                d.start_win = cur_pos;
            }
            SetCapture(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let (was_active, was_moved) = {
                let mut d = gb.drag.lock().unwrap();
                let a = d.active;
                let m = d.moved;
                d.active = false;
                d.moved = false;
                (a, m)
            };
            if was_active {
                ReleaseCapture();
                if was_moved {
                    snap_and_clamp_px(hwnd, gb, true);
                } else {
                    (gb.callback)(BubbleAction::Click);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            show_native_context_menu(hwnd, gb);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn snap_and_clamp_px(hwnd: HWND, gb: &GlobalBubble, notify_save: bool) {
    let (nx, ny, scale) = {
        let mut st = gb.state.lock().unwrap();
        let sz = st.size_px;
        let margin = (6.0 * st.dpi_scale).round() as i32;
        let snap = (76.0 * st.dpi_scale).round() as i32;
        let cx = st.pos_px.0 + sz / 2;
        let cy = st.pos_px.1 + sz / 2;
        let (wx, wy, ww, wh) = st
            .work_areas_px
            .iter()
            .copied()
            .find(|(x, y, w, h)| cx >= *x && cx <= x + w && cy >= *y && cy <= y + h)
            .or_else(|| st.work_areas_px.first().copied())
            .unwrap_or((0, 0, 1920, 1032));

        let min_x = wx + margin;
        let max_x = (wx + ww - sz - margin).max(min_x);
        let min_y = wy + margin;
        let max_y = (wy + wh - sz - margin).max(min_y);

        let mut x = st.pos_px.0.clamp(min_x, max_x);
        let mut y = st.pos_px.1.clamp(min_y, max_y);
        if x - min_x < snap {
            x = min_x;
        } else if max_x - x < snap {
            x = max_x;
        }
        if y - min_y < snap {
            y = min_y;
        } else if max_y - y < snap {
            y = max_y;
        }
        st.pos_px = (x, y);
        (x, y, st.dpi_scale)
    };

    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        nx,
        ny,
        0,
        0,
        SWP_NOSIZE | SWP_NOACTIVATE,
    );
    if notify_save {
        (gb.callback)(BubbleAction::DragEnd {
            x_dip: nx as f64 / scale,
            y_dip: ny as f64 / scale,
        });
    }
}

unsafe fn show_native_context_menu(hwnd: HWND, gb: &GlobalBubble) {
    let hmenu = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }
    let w_str = |s: &str| -> Vec<u16> { format!("{}\0", s).encode_utf16().collect() };
    let l1 = w_str("Mở cửa sổ chat");
    let l2 = w_str("Mở Zalo PC");
    let l3 = w_str("Tắt bong bóng (giữ Zalo PC)");
    let l4 = w_str("Thoát cả Zalo PC");

    AppendMenuW(hmenu, MF_STRING, IDM_OPEN_CHAT, l1.as_ptr());
    AppendMenuW(hmenu, MF_STRING, IDM_OPEN_ZALO, l2.as_ptr());
    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
    AppendMenuW(hmenu, MF_STRING, IDM_QUIT_KEEP, l3.as_ptr());
    AppendMenuW(hmenu, MF_STRING, IDM_QUIT_ALL, l4.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        hmenu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    ) as usize;
    DestroyMenu(hmenu);

    match cmd {
        IDM_OPEN_CHAT => (gb.callback)(BubbleAction::MenuAction("open_chat")),
        IDM_OPEN_ZALO => (gb.callback)(BubbleAction::MenuAction("open_zalo")),
        IDM_QUIT_KEEP => (gb.callback)(BubbleAction::MenuAction("quit_keep")),
        IDM_QUIT_ALL => (gb.callback)(BubbleAction::MenuAction("quit_all")),
        _ => {}
    }
}

// ---------------- Bộ vẽ 32-bit Per-Pixel Premultiplied Alpha (4x Supersampled) ----------------

unsafe fn paint_layered_bubble(hwnd: HWND, gb: &GlobalBubble) {
    let (sz, pos, status, unread, initial, avatar, hovered, hover_close, ping_glow) = {
        let st = gb.state.lock().unwrap();
        (
            st.size_px,
            st.pos_px,
            st.status.clone(),
            st.unread,
            st.initial,
            st.avatar.clone(),
            st.hovered,
            st.hover_close,
            st.ping_glow,
        )
    };

    let screen_dc = GetDC(null_mut());
    let mem_dc = CreateCompatibleDC(screen_dc);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: sz,
            biHeight: -sz, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: (sz * sz * 4) as u32,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [zeroed()],
    };

    let mut bits_ptr: *mut c_void = null_mut();
    let hbmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, null_mut(), 0);
    if !hbmp.is_null() && !bits_ptr.is_null() {
        let old_bmp = SelectObject(mem_dc, hbmp);
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (sz * sz * 4) as usize);

        render_bubble_bgra(
            pixels,
            sz,
            &status,
            unread,
            initial,
            avatar.as_deref(),
            hovered,
            hover_close,
            ping_glow,
        );

        let pt_dst = POINT { x: pos.0, y: pos.1 };
        let wnd_size = SIZE { cx: sz, cy: sz };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        UpdateLayeredWindow(
            hwnd,
            screen_dc,
            &pt_dst,
            &wnd_size,
            mem_dc,
            &pt_src,
            0,
            &blend,
            ULW_ALPHA,
        );

        SelectObject(mem_dc, old_bmp);
        DeleteObject(hbmp);
    }

    DeleteDC(mem_dc);
    ReleaseDC(null_mut(), screen_dc);
}

#[inline]
fn blend_over(dst: &mut [f32; 4], src_r: f32, src_g: f32, src_b: f32, src_a: f32) {
    if src_a <= 0.0 {
        return;
    }
    let inv = 1.0 - src_a;
    dst[0] = src_r * src_a + dst[0] * inv;
    dst[1] = src_g * src_a + dst[1] * inv;
    dst[2] = src_b * src_a + dst[2] * inv;
    dst[3] = src_a + dst[3] * inv;
}

#[inline]
fn circle_cov(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
    (r + 0.5 - d).clamp(0.0, 1.0)
}

#[inline]
fn rrect_cov(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - r;
    let hy = (y1 - y0) * 0.5 - r;
    let qx = (x - cx).abs() - hx;
    let qy = (y - cy).abs() - hy;
    let out_d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
    (0.5 - out_d).clamp(0.0, 1.0)
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '+' => [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        _ => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
    }
}

fn sample_glyph_text(x: f32, y: f32, text: &str, cx: f32, cy: f32, px_scale: f32) -> bool {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return false;
    }
    let total_w = (chars.len() as f32 * 6.0 - 1.0) * px_scale;
    let total_h = 7.0 * px_scale;
    let x0 = cx - total_w * 0.5;
    let y0 = cy - total_h * 0.5;
    if x < x0 || x >= x0 + total_w || y < y0 || y >= y0 + total_h {
        return false;
    }
    let gx = ((x - x0) / px_scale) as usize;
    let gy = ((y - y0) / px_scale) as usize;
    if gy >= 7 {
        return false;
    }
    let char_idx = gx / 6;
    let col = gx % 6;
    if col >= 5 || char_idx >= chars.len() {
        return false;
    }
    let rows = glyph_5x7(chars[char_idx]);
    (rows[gy] & (1 << (4 - col))) != 0
}

fn render_bubble_bgra(
    pixels: &mut [u8],
    sz: i32,
    status: &str,
    unread: u64,
    initial: char,
    avatar: Option<&DecodedAvatar>,
    hovered: bool,
    hover_close: bool,
    ping_glow: bool,
) {
    let k = 84.0 / sz as f32;
    let status_rgb: (f32, f32, f32) = match status {
        "connected" => (0.184, 0.702, 0.267), // #2fb344
        "connecting" | "reconnecting" | "qr" | "qr_loading" | "scanned" => (0.961, 0.624, 0.0), // #f59f00
        _ => (0.678, 0.710, 0.741), // #adb5bd
    };

    let badge_str = if unread > 9 {
        "9+".to_string()
    } else if unread > 0 {
        unread.to_string()
    } else {
        String::new()
    };
    let badge_x0 = if unread > 9 { 53.0 } else { 58.0 };

    for py in 0..sz {
        for px in 0..sz {
            let x = (px as f32 + 0.5) * k;
            let y = (py as f32 + 0.5) * k;
            let mut acc = [0.0f32; 4]; // R, G, B, A (unpremultiplied in blend_over, premultiplied on output)

            // 1. Bóng đổ mềm quanh avatar tròn (center 40, 46.5)
            let d_sh = ((x - 40.0).powi(2) + (y - 46.5).powi(2)).sqrt();
            if d_sh < 36.5 {
                let t = ((36.5 - d_sh) / 7.5).clamp(0.0, 1.0);
                blend_over(&mut acc, 0.0, 0.0, 0.0, 0.30 * t * t);
            }
            if ping_glow {
                let d_pg = ((x - 40.0).powi(2) + (y - 44.0).powi(2)).sqrt();
                if d_pg >= 28.0 && d_pg <= 36.0 {
                    let g = 1.0 - ((d_pg - 32.0).abs() / 4.0);
                    blend_over(&mut acc, 0.07, 0.72, 0.35, 0.55 * g.clamp(0.0, 1.0));
                }
            }

            // 2. Vòng tròn trắng viền ngoài Avatar (center 40, 44, r=30)
            let cov_outer = circle_cov(x, y, 40.0, 44.0, 30.0);
            if cov_outer > 0.0 {
                blend_over(&mut acc, 1.0, 1.0, 1.0, cov_outer);
            }

            // 3. Nội dung Avatar bên trong (center 40, 44, r=27)
            let cov_inner = circle_cov(x, y, 40.0, 44.0, 27.0);
            if cov_inner > 0.0 {
                if let Some(av) = avatar {
                    let u = ((x - 13.0) / 54.0).clamp(0.0, 0.9999);
                    let v = ((y - 17.0) / 54.0).clamp(0.0, 0.9999);
                    let ix = (u * av.w as f32) as usize;
                    let iy = (v * av.h as f32) as usize;
                    let off = (iy * av.w as usize + ix) * 4;
                    if off + 3 < av.rgba.len() {
                        blend_over(
                            &mut acc,
                            av.rgba[off] as f32 / 255.0,
                            av.rgba[off + 1] as f32 / 255.0,
                            av.rgba[off + 2] as f32 / 255.0,
                            cov_inner,
                        );
                    }
                } else {
                    blend_over(&mut acc, 0.910, 0.933, 0.969, cov_inner); // #e8eef7
                    let init_s = initial.to_string();
                    if sample_glyph_text(x, y, &init_s, 40.0, 44.0, 3.2) {
                        blend_over(&mut acc, 0.0, 0.408, 1.0, cov_inner); // #0068ff
                    }
                }
            }

            // 4. Icon góc phải dưới (#app: rounded rect [56..78, 58..80], r=6)
            let app_outer = rrect_cov(x, y, 56.0, 58.0, 78.0, 80.0, 6.0);
            if app_outer > 0.0 {
                blend_over(&mut acc, 1.0, 1.0, 1.0, app_outer);
                let app_in = rrect_cov(x, y, 58.0, 60.0, 76.0, 78.0, 4.5);
                if app_in > 0.0 {
                    blend_over(&mut acc, 0.071, 0.722, 0.353, app_in); // #12b85a
                    // Khung bong bóng chat nhỏ màu trắng bên trong
                    let icon_box = rrect_cov(x, y, 62.0, 64.5, 72.0, 72.5, 2.0);
                    if icon_box > 0.0 {
                        blend_over(&mut acc, 1.0, 1.0, 1.0, icon_box);
                    }
                }
            }

            // 5. Chấm trạng thái kết nối góc trái dưới (#status: center 18, 70, r=6)
            let st_out = circle_cov(x, y, 18.0, 70.0, 6.2);
            if st_out > 0.0 {
                blend_over(&mut acc, 1.0, 1.0, 1.0, st_out);
                let st_in = circle_cov(x, y, 18.0, 70.0, 4.2);
                if st_in > 0.0 {
                    blend_over(&mut acc, status_rgb.0, status_rgb.1, status_rgb.2, st_in);
                }
            }

            // 6. Badge đếm tin chưa đọc góc phải trên (#badge)
            if !badge_str.is_empty() {
                let b_out = rrect_cov(x, y, badge_x0, 4.0, 82.0, 28.0, 12.0);
                if b_out > 0.0 {
                    blend_over(&mut acc, 1.0, 1.0, 1.0, b_out);
                    let b_in = rrect_cov(x, y, badge_x0 + 2.0, 6.0, 80.0, 26.0, 10.0);
                    if b_in > 0.0 {
                        blend_over(&mut acc, 0.941, 0.243, 0.243, b_in); // #f03e3e
                        let bcx = (badge_x0 + 82.0) * 0.5;
                        if sample_glyph_text(x, y, &badge_str, bcx, 16.0, 1.55) {
                            blend_over(&mut acc, 1.0, 1.0, 1.0, b_in);
                        }
                    }
                }
            }

            // 7. Nút X đóng bong bóng góc trái trên khi đưa chuột lại (#close: center 15, 17, r=11)
            if hovered {
                let c_out = circle_cov(x, y, 15.0, 17.0, 11.0);
                if c_out > 0.0 {
                    blend_over(&mut acc, 1.0, 1.0, 1.0, c_out);
                    let c_in = circle_cov(x, y, 15.0, 17.0, 9.3);
                    if c_in > 0.0 {
                        if hover_close {
                            blend_over(&mut acc, 0.878, 0.192, 0.192, c_in); // #e03131
                        } else {
                            blend_over(&mut acc, 0.13, 0.14, 0.16, c_in * 0.92);
                        }
                        // Vẽ chữ X trắng ở tâm (15, 17)
                        let dx = x - 15.0;
                        let dy = y - 17.0;
                        if dx.abs() <= 4.2 && dy.abs() <= 4.2 {
                            let d1 = (dx - dy).abs() * 0.7071;
                            let d2 = (dx + dy).abs() * 0.7071;
                            let x_cov = (1.15 - d1.min(d2)).clamp(0.0, 1.0);
                            if x_cov > 0.0 {
                                blend_over(&mut acc, 1.0, 1.0, 1.0, x_cov * c_in);
                            }
                        }
                    }
                }
            }

            // Ghi ra bộ đệm DIB theo chuẩn BGRA Premultiplied Alpha cho UpdateLayeredWindow
            let idx = ((py * sz + px) * 4) as usize;
            let a = acc[3].clamp(0.0, 1.0);
            pixels[idx] = (acc[2].clamp(0.0, 1.0) * a * 255.0).round() as u8; // B
            pixels[idx + 1] = (acc[1].clamp(0.0, 1.0) * a * 255.0).round() as u8; // G
            pixels[idx + 2] = (acc[0].clamp(0.0, 1.0) * a * 255.0).round() as u8; // R
            pixels[idx + 3] = (a * 255.0).round() as u8; // A
        }
    }
}
