#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
mod native_bubble;
mod store;
mod zalo_crypto;
mod zalo_http;
mod zalo_pc;
mod zalo_ws;

use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        Arc,
    },
    time::Duration,
};
use store::{default_quick_replies, StickerRef, Store};
use tauri::{
    image::Image,
    menu::{CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, LogicalPosition, LogicalSize, Manager, Position, Size, Theme, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent, Wry,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tokio::sync::Mutex;
use zalo_http::{now_ms, PasteImageInput};
use zalo_ws::ZaloService;

const BUBBLE_SIZE: f64 = 66.0;
const SNAP_DISTANCE: f64 = 76.0; // ~2cm DIP
const EDGE_MARGIN: f64 = 6.0;
const SINGLE_INSTANCE_ADDR: &str = "127.0.0.1:49381";
const CHAT_HIBERNATE_MS: i64 = 45_000; // Ẩn cửa sổ chat quá 45s -> tự giải phóng hoàn toàn WebView2 để trả RAM về ~16MB
#[cfg(target_os = "windows")]
const WEBVIEW2_BROWSER_ARGS: &str = "--disable-features=Translate,msWebOOUI,msPdfOOUI,msSmartScreenProtection,AutofillServerCommunication,MediaRouter --js-flags=--max-old-space-size=96";

const BB_INIT_SCRIPT: &str = r#"
(function () {
  if (window.bb) return;
  const map = new Map();
  window.__bbEmit = function (channel, data) {
    const set = map.get(channel);
    if (!set) return;
    for (const fn of Array.from(set)) {
      try { fn(data); } catch (e) { console.error("[bb.on]", channel, e); }
    }
  };
  const inv = (cmd, payload) => window.__TAURI_INTERNALS__.invoke(cmd, payload);
  window.bb = {
    invoke: (channel, ...args) => inv("bb_invoke", { channel, args }),
    send: (channel, payload) => { inv("bb_send", { channel, payload: payload === undefined ? null : payload }).catch(() => {}); },
    on: (channel, cb) => {
      if (!map.has(channel)) map.set(channel, new Set());
      map.get(channel).add(cb);
      return () => map.get(channel)?.delete(cb);
    }
  };

  window.addEventListener("DOMContentLoaded", () => {
    const path = location.pathname || "";
    if (path.endsWith("chat.html")) {
      document.addEventListener("click", (e) => {
        const a = e.target.closest && e.target.closest("a[href]");
        if (a && /^https?:\/\//i.test(a.href)) {
          e.preventDefault();
          window.bb.invoke("open:url", a.href);
        }
      }, true);
      window.addEventListener("keydown", (e) => {
        if (e.key === "Escape" && !e.ctrlKey && !e.altKey && !e.metaKey) {
          e.preventDefault();
          window.bb.invoke("chat:hide");
        } else if (e.key === "Tab" && e.ctrlKey) {
          e.preventDefault();
          window.__bbEmit("chat:cycle", e.shiftKey ? -1 : 1);
        } else if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) {
          e.preventDefault();
          window.bb.invoke("chat:toggleLabels");
        } else if (e.ctrlKey && !e.altKey && (e.code === "KeyQ" || e.key.toLowerCase() === "q")) {
          e.preventDefault();
          window.__bbEmit("chat:toggleList", null);
        } else if ((e.ctrlKey || e.metaKey) && !e.altKey && (e.code === "KeyW" || e.key.toLowerCase() === "w")) {
          e.preventDefault();
          window.bb.invoke("chat:closeActiveOrHide");
        }
      }, true);
    } else if (path.endsWith("options.html")) {
      window.addEventListener("keydown", (e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          window.bb.invoke("options:close");
        }
      }, true);
    }
  });
})();
"#;

pub struct AppContext {
    pub store: Arc<Mutex<Store>>,
    pub zalo: Arc<ZaloService>,
    pub tray: std::sync::Mutex<Option<TrayIcon<Wry>>>,
    pub is_autostart: bool,
    pub quitting: AtomicBool,
    pub zalo_pc_running: AtomicI64, // -1 = chưa biết, 0 = tắt, 1 = đang chạy
    pub dragging_bubble: AtomicBool,
    pub last_drag_ms: AtomicI64,
    pub last_chat_blur_ms: AtomicI64,
    pub chat_hidden_since_ms: AtomicI64, // >0 khi cửa sổ chat đang ẩn (để đếm ngủ đông giải phóng RAM)
}

fn log_line(msg: &str) {
    let log_path = Store::user_data_dir().join("app.log");
    let _ = fs::create_dir_all(Store::user_data_dir());
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(f, "[{}] {}", now_ms(), msg);
    }
}

fn emit_to_window(win: &WebviewWindow, channel: &str, payload: &Value) {
    let Ok(ch_js) = serde_json::to_string(channel) else {
        return;
    };
    let Ok(mut data_js) = serde_json::to_string(payload) else {
        return;
    };
    if data_js.contains('\u{2028}') || data_js.contains('\u{2029}') {
        data_js = data_js
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
    }
    let script = format!("window.__bbEmit && window.__bbEmit({}, {});", ch_js, data_js);
    let _ = win.eval(&script);
}

fn broadcast_all(app: &AppHandle, channel: &str, payload: &Value) {
    for label in ["bubble", "chat", "options"] {
        if let Some(w) = app.get_webview_window(label) {
            emit_to_window(&w, channel, payload);
        }
    }
}

#[cfg(target_os = "windows")]
fn show_window_no_activate(win: &WebviewWindow, topmost: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
        SW_SHOWNOACTIVATE,
    };
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            ShowWindow(hwnd.0 as _, SW_SHOWNOACTIVATE);
            if topmost {
                SetWindowPos(
                    hwnd.0 as _,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    } else {
        let _ = win.show();
    }
}

#[cfg(not(target_os = "windows"))]
fn show_window_no_activate(win: &WebviewWindow, topmost: bool) {
    let _ = win.show();
    if topmost {
        let _ = win.set_always_on_top(true);
    }
}

fn get_primary_work_area(app: &AppHandle) -> (f64, f64, f64, f64) {
    if let Ok(Some(m)) = app.primary_monitor() {
        let scale = m.scale_factor();
        let pos = m.position().to_logical::<f64>(scale);
        let size = m.size().to_logical::<f64>(scale);
        // Trừ hao ~48px thanh Taskbar dưới cùng
        return (pos.x, pos.y, size.width, (size.height - 48.0).max(300.0));
    }
    (0.0, 0.0, 1920.0, 1032.0)
}

fn get_matching_work_area(app: &AppHandle, x: f64, y: f64) -> (f64, f64, f64, f64) {
    if let Ok(monitors) = app.available_monitors() {
        for m in monitors {
            let scale = m.scale_factor();
            let pos = m.position().to_logical::<f64>(scale);
            let size = m.size().to_logical::<f64>(scale);
            let h = (size.height - 48.0).max(300.0);
            if x >= pos.x && x <= pos.x + size.width && y >= pos.y && y <= pos.y + size.height {
                return (pos.x, pos.y, size.width, h);
            }
        }
    }
    get_primary_work_area(app)
}

#[cfg(not(target_os = "windows"))]
fn is_point_on_any_screen(app: &AppHandle, cx: f64, cy: f64) -> bool {
    if let Ok(monitors) = app.available_monitors() {
        if monitors.is_empty() {
            return true;
        }
        for m in monitors {
            let scale = m.scale_factor();
            let pos = m.position().to_logical::<f64>(scale);
            let size = m.size().to_logical::<f64>(scale);
            if cx >= pos.x && cx <= pos.x + size.width && cy >= pos.y && cy <= pos.y + size.height {
                return true;
            }
        }
        return false;
    }
    true
}

#[cfg(target_os = "windows")]
fn get_work_areas_px(app: &AppHandle) -> Vec<(i32, i32, i32, i32)> {
    let mut out = Vec::new();
    if let Ok(monitors) = app.available_monitors() {
        for m in monitors {
            let scale = m.scale_factor();
            let p = m.position();
            let s = m.size();
            let tb = (48.0 * scale).round() as i32;
            out.push((p.x, p.y, s.width as i32, (s.height as i32 - tb).max(300)));
        }
    }
    if out.is_empty() {
        out.push((0, 0, 1920, 1032));
    }
    out
}

async fn create_bubble_window(app: &AppHandle) -> Option<WebviewWindow> {
    let ctx = app.state::<Arc<AppContext>>();
    let (wa_x, wa_y, wa_w, wa_h) = get_primary_work_area(app);
    let (bx, by) = {
        let st = ctx.store.lock().await;
        if let Some(p) = st.data.settings.get("bubblePos").and_then(|v| v.as_object()) {
            let px = p.get("x").and_then(|v| v.as_f64()).unwrap_or(wa_x + wa_w - BUBBLE_SIZE - 8.0);
            let py = p.get("y").and_then(|v| v.as_f64()).unwrap_or(wa_y + (wa_h * 0.35).round());
            (px, py)
        } else {
            (wa_x + wa_w - BUBBLE_SIZE - 8.0, wa_y + (wa_h * 0.35).round())
        }
    };

    #[cfg(target_os = "windows")]
    {
        let ah = app.clone();
        native_bubble::init_native_bubble((bx, by), get_work_areas_px(app), move |action| {
            let a = ah.clone();
            let fut: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(async move {
                match action {
                    native_bubble::BubbleAction::Click => toggle_chat_from_bubble(&a).await,
                    native_bubble::BubbleAction::Close => quit_application(&a, false).await,
                    native_bubble::BubbleAction::DragEnd { x_dip, y_dip } => {
                        let c = a.state::<Arc<AppContext>>();
                        c.store.lock().await.data.settings.insert(
                            "bubblePos".into(),
                            json!({ "x": x_dip.round() as i64, "y": y_dip.round() as i64 }),
                        );
                        Store::schedule_save(&c.store);
                    }
                    native_bubble::BubbleAction::MenuAction(cmd) => {
                        handle_menu_action(&a, cmd).await;
                    }
                }
            });
            tauri::async_runtime::spawn(fut);
        });
        return None;
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(existing) = app.get_webview_window("bubble") {
            return Some(existing);
        }
        let builder = WebviewWindowBuilder::new(app, "bubble", WebviewUrl::App("bubble.html".into()))
            .title("Danika Bubble")
            .inner_size(BUBBLE_SIZE, BUBBLE_SIZE)
            .position(bx, by)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false)
            .initialization_script(BB_INIT_SCRIPT);

        let win = builder.build().ok()?;
        snap_bubble_window(app, &win).await;
        Some(win)
    }
}

async fn snap_bubble_window(app: &AppHandle, win: &WebviewWindow) {
    let _ = win.set_size(Size::Logical(LogicalSize::new(BUBBLE_SIZE, BUBBLE_SIZE)));
    let scale = win.scale_factor().unwrap_or(1.0);
    let Ok(phys_pos) = win.outer_position() else {
        return;
    };
    let cur = phys_pos.to_logical::<f64>(scale);
    let (wa_x, wa_y, wa_w, wa_h) = get_matching_work_area(app, cur.x + BUBBLE_SIZE / 2.0, cur.y + BUBBLE_SIZE / 2.0);
    let min_x = wa_x + EDGE_MARGIN;
    let max_x = wa_x + wa_w - BUBBLE_SIZE - EDGE_MARGIN;
    let min_y = wa_y + EDGE_MARGIN;
    let max_y = wa_y + wa_h - BUBBLE_SIZE - EDGE_MARGIN;

    let mut x = cur.x.clamp(min_x, max_x);
    let mut y = cur.y.clamp(min_y, max_y);
    if x - min_x < SNAP_DISTANCE {
        x = min_x;
    } else if max_x - x < SNAP_DISTANCE {
        x = max_x;
    }
    if y - min_y < SNAP_DISTANCE {
        y = min_y;
    } else if max_y - y < SNAP_DISTANCE {
        y = max_y;
    }
    let rx = x.round();
    let ry = y.round();
    let _ = win.set_position(Position::Logical(LogicalPosition::new(rx, ry)));

    let ctx = app.state::<Arc<AppContext>>();
    {
        let mut st = ctx.store.lock().await;
        st.data
            .settings
            .insert("bubblePos".into(), json!({ "x": rx as i64, "y": ry as i64 }));
    }
    Store::schedule_save(&ctx.store);
}

async fn should_show_bubble(ctx: &AppContext) -> bool {
    if ctx.quitting.load(Ordering::SeqCst) {
        return false;
    }
    let z = ctx.zalo_pc_running.load(Ordering::SeqCst);
    if z < 0 {
        return false;
    }
    if z == 1 {
        return true;
    }
    !ctx.store.lock().await.get_bool("syncClose", true)
}

async fn ensure_bubble_alive(app: &AppHandle, force_reload: bool) {
    let ctx = app.state::<Arc<AppContext>>();

    #[cfg(target_os = "windows")]
    {
        let _ = force_reload;
        let vis = should_show_bubble(&ctx).await;
        native_bubble::set_bubble_visible(vis, get_work_areas_px(app));
        return;
    }

    #[cfg(not(target_os = "windows"))]
    {
        if ctx.dragging_bubble.load(Ordering::SeqCst) {
            if now_ms() - ctx.last_drag_ms.load(Ordering::SeqCst) < 3000 {
                return;
            }
            ctx.dragging_bubble.store(false, Ordering::SeqCst);
        }
        if !should_show_bubble(&ctx).await {
            if let Some(w) = app.get_webview_window("bubble") {
                let _ = w.hide();
            }
            return;
        }

        let Some(win) = create_bubble_window(app).await else {
            return;
        };
        if win.is_minimized().unwrap_or(false) {
            let _ = win.unminimize();
        }
        let scale = win.scale_factor().unwrap_or(1.0);
        if let Ok(p) = win.outer_position() {
            let l = p.to_logical::<f64>(scale);
            if !is_point_on_any_screen(app, l.x + BUBBLE_SIZE / 2.0, l.y + BUBBLE_SIZE / 2.0) {
                snap_bubble_window(app, &win).await;
            }
        }
        show_window_no_activate(&win, true);
        if force_reload {
            let _ = win.eval("location.reload()");
        }
    }
}

async fn ensure_chat_window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(w) = app.get_webview_window("chat") {
        return Some(w);
    }
    let ctx = app.state::<Arc<AppContext>>();
    let (dark, always_top) = {
        let st = ctx.store.lock().await;
        (
            st.get_bool("darkMode", false),
            st.get_bool("alwaysOnTopChat", true),
        )
    };
    let (cx, cy) = compute_chat_pos_near_bubble(app, 460.0, 760.0);

    let mut builder = WebviewWindowBuilder::new(app, "chat", WebviewUrl::App("chat.html".into()))
        .title("Danika x TeamPTS - Chatbox")
        .inner_size(460.0, 760.0)
        .min_inner_size(360.0, 480.0)
        .position(cx, cy)
        .always_on_top(always_top)
        .theme(Some(if dark { Theme::Dark } else { Theme::Light }))
        .visible(false)
        .initialization_script(BB_INIT_SCRIPT);

    #[cfg(target_os = "windows")]
    {
        builder = builder.additional_browser_args(WEBVIEW2_BROWSER_ARGS);
    }

    let win = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            log_line(&format!("Lỗi tạo cửa sổ chat: {}", e));
            return None;
        }
    };
    if let Ok(ico) = Image::from_bytes(include_bytes!("../icons/icon.ico")) {
        let _ = win.set_icon(ico);
    }

    let app_clone = app.clone();
    win.on_window_event(move |evt| {
        let ctx = app_clone.state::<Arc<AppContext>>();
        match evt {
            WindowEvent::CloseRequested { api, .. } => {
                if !ctx.quitting.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let a = app_clone.clone();
                    tauri::async_runtime::spawn(async move {
                        hide_chat_window(&a).await;
                    });
                }
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    ctx.last_chat_blur_ms.store(now_ms(), Ordering::SeqCst);
                }
                let a = app_clone.clone();
                tauri::async_runtime::spawn(async move {
                    update_active_read_state(&a).await;
                });
            }
            _ => {}
        }
    });

    Some(win)
}

fn compute_chat_pos_near_bubble(app: &AppHandle, w: f64, h: f64) -> (f64, f64) {
    #[cfg(target_os = "windows")]
    if let Some((bx, by, bsz)) = native_bubble::get_bubble_rect_dip() {
        let (wa_x, wa_y, wa_w, wa_h) = get_matching_work_area(app, bx + bsz / 2.0, by + bsz / 2.0);
        let on_right = bx + bsz / 2.0 > wa_x + wa_w / 2.0;
        let mut x = if on_right { bx - w - 8.0 } else { bx + bsz + 8.0 };
        let y = (by - 40.0).clamp(wa_y, (wa_y + wa_h - h).max(wa_y));
        x = x.clamp(wa_x, (wa_x + wa_w - w).max(wa_x));
        return (x.round(), y.round());
    }

    if let Some(bwin) = app.get_webview_window("bubble") {
        let scale = bwin.scale_factor().unwrap_or(1.0);
        if let Ok(bp) = bwin.outer_position() {
            let b = bp.to_logical::<f64>(scale);
            let (wa_x, wa_y, wa_w, wa_h) = get_matching_work_area(app, b.x + BUBBLE_SIZE / 2.0, b.y + BUBBLE_SIZE / 2.0);
            let on_right = b.x + BUBBLE_SIZE / 2.0 > wa_x + wa_w / 2.0;
            let mut x = if on_right {
                b.x - w - 8.0
            } else {
                b.x + BUBBLE_SIZE + 8.0
            };
            let y = (b.y - 40.0).clamp(wa_y, (wa_y + wa_h - h).max(wa_y));
            x = x.clamp(wa_x, (wa_x + wa_w - w).max(wa_x));
            return (x.round(), y.round());
        }
    }
    let (wa_x, wa_y, wa_w, wa_h) = get_primary_work_area(app);
    (
        (wa_x + wa_w - w - 84.0).max(wa_x),
        (wa_y + (wa_h - h) * 0.35).max(wa_y),
    )
}

async fn show_chat_window(app: &AppHandle, thread_key: Option<String>, focus: bool) {
    ensure_bubble_alive(app, false).await;
    let ctx = app.state::<Arc<AppContext>>();
    ctx.chat_hidden_since_ms.store(0, Ordering::SeqCst);

    if let Some(ref k) = thread_key {
        open_thread_tab(app, k).await;
    }

    let was_existing = app.get_webview_window("chat").is_some();
    let Some(win) = ensure_chat_window(app).await else {
        return;
    };

    if !was_existing || !win.is_visible().unwrap_or(false) {
        let scale = win.scale_factor().unwrap_or(1.0);
        let (cw, ch) = win
            .outer_size()
            .map(|s| {
                let l = s.to_logical::<f64>(scale);
                (l.width, l.height)
            })
            .unwrap_or((460.0, 760.0));
        let (nx, ny) = compute_chat_pos_near_bubble(app, cw, ch);
        let _ = win.set_position(Position::Logical(LogicalPosition::new(nx, ny)));
    }

    if win.is_minimized().unwrap_or(false) {
        let _ = win.unminimize();
    }
    if focus {
        let _ = win.show();
        let _ = win.set_focus();
    } else {
        let always_top = ctx.store.lock().await.get_bool("alwaysOnTopChat", true);
        show_window_no_activate(&win, always_top);
    }
    update_active_read_state(app).await;
}

async fn hide_chat_window(app: &AppHandle) {
    let ctx = app.state::<Arc<AppContext>>();
    if let Some(w) = app.get_webview_window("chat") {
        let _ = w.hide();
        ctx.chat_hidden_since_ms.store(now_ms(), Ordering::SeqCst);
    }
    update_active_read_state(app).await;
}

async fn toggle_chat_from_bubble(app: &AppHandle) {
    let ctx = app.state::<Arc<AppContext>>();
    if let Some(w) = app.get_webview_window("chat") {
        let is_open = w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false);
        let focused_recently =
            w.is_focused().unwrap_or(false) || (now_ms() - ctx.last_chat_blur_ms.load(Ordering::SeqCst) < 400);
        if is_open && focused_recently {
            hide_chat_window(app).await;
            return;
        }
    }
    let top_key = ctx
        .zalo
        .unread_threads_filtered()
        .await
        .first()
        .and_then(|t| t.get("key").and_then(|v| v.as_str()).map(|s| s.to_string()));
    show_chat_window(app, top_key, true).await;
}

async fn toggle_options_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("options") {
        let _ = w.destroy();
        return;
    }
    let ctx = app.state::<Arc<AppContext>>();
    let (dark, always_top) = {
        let st = ctx.store.lock().await;
        (
            st.get_bool("darkMode", false),
            st.get_bool("alwaysOnTopChat", true),
        )
    };

    let mut builder = WebviewWindowBuilder::new(app, "options", WebviewUrl::App("options.html".into()))
        .title("Option - Danika x TeamPTS - Chatbox")
        .inner_size(520.0, 640.0)
        .min_inner_size(420.0, 480.0)
        .always_on_top(always_top)
        .theme(Some(if dark { Theme::Dark } else { Theme::Light }))
        .visible(false)
        .initialization_script(BB_INIT_SCRIPT);

    #[cfg(target_os = "windows")]
    {
        // Phải khớp 100% additional_browser_args với cửa sổ chat cùng UserDataFolder để tránh lỗi WebView2 0x8007139F (ERROR_INVALID_STATE)
        builder = builder.additional_browser_args(WEBVIEW2_BROWSER_ARGS);
    }

    if let Some(cwin) = app.get_webview_window("chat") {
        if cwin.is_visible().unwrap_or(false) {
            let sc = cwin.scale_factor().unwrap_or(1.0);
            if let (Ok(cp), Ok(cs)) = (cwin.outer_position(), cwin.outer_size()) {
                let cl = cp.to_logical::<f64>(sc);
                let csz = cs.to_logical::<f64>(sc);
                let (wa_x, wa_y, wa_w, wa_h) = get_matching_work_area(app, cl.x, cl.y);
                let ox = if cl.x - 530.0 >= wa_x {
                    cl.x - 530.0
                } else {
                    (cl.x + csz.width + 10.0).min(wa_x + wa_w - 520.0).max(wa_x)
                };
                let oy = cl.y.clamp(wa_y, (wa_y + wa_h - 640.0).max(wa_y));
                builder = builder.position(ox.round(), oy.round());
            }
        }
    }

    match builder.build() {
        Ok(win) => {
            if let Ok(ico) = Image::from_bytes(include_bytes!("../icons/icon.ico")) {
                let _ = win.set_icon(ico);
            }
            let _ = win.show();
            let _ = win.set_focus();
        }
        Err(e) => {
            log_line(&format!("Lỗi tạo cửa sổ options: {}", e));
        }
    }
}

async fn update_active_read_state(app: &AppHandle) {
    let ctx = app.state::<Arc<AppContext>>();
    let visible_and_focused = app
        .get_webview_window("chat")
        .map(|w| {
            w.is_visible().unwrap_or(false)
                && !w.is_minimized().unwrap_or(false)
                && w.is_focused().unwrap_or(false)
        })
        .unwrap_or(false);

    let active_tab = if visible_and_focused {
        ctx.store.lock().await.active_tab()
    } else {
        None
    };
    *ctx.zalo.active_key.lock().await = active_tab.clone();
    if let Some(ref k) = active_tab {
        ctx.zalo.mark_read(k).await;
    }
    broadcast_unread(app).await;
}

async fn broadcast_unread(app: &AppHandle) {
    let ctx = app.state::<Arc<AppContext>>();
    let threads = ctx.zalo.unread_threads_filtered().await;
    let total: u64 = threads
        .iter()
        .map(|t| t.get("unread").and_then(|v| v.as_u64()).unwrap_or(0))
        .sum();
    let top = threads.first().cloned().unwrap_or(Value::Null);
    let me = ctx.store.lock().await.data.me.clone();

    broadcast_all(
        app,
        "zalo:unread",
        &json!({
            "total": total,
            "top": top,
            "me": me,
        }),
    );

    #[cfg(target_os = "windows")]
    {
        let (disp_name, disp_ava) = if total > 0 {
            (
                top.get("name").and_then(|v| v.as_str()).unwrap_or("D").to_string(),
                top.get("avatar").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            )
        } else if let Some(ref m) = me {
            (m.name.clone(), m.avatar.clone())
        } else {
            ("D".to_string(), String::new())
        };
        native_bubble::update_bubble_state(None, Some(total), Some(&disp_name), Some(&disp_ava), false);
    }

    let tip = if total > 0 {
        format!("Danika x TeamPTS - {} tin chưa đọc", total)
    } else {
        "Danika x TeamPTS - Chatbox".to_string()
    };
    if let Ok(guard) = ctx.tray.lock() {
        if let Some(ref tr) = *guard {
            let _ = tr.set_tooltip(Some(&tip));
        }
    };
}

async fn open_thread_tab(app: &AppHandle, key: &str) {
    let ctx = app.state::<Arc<AppContext>>();
    let (tabs, active) = {
        let mut st = ctx.store.lock().await;
        let mut tabs = st.open_tabs();
        if !tabs.iter().any(|x| x == key) {
            tabs.push(key.to_string());
        }
        if tabs.len() > 8 {
            let drop_n = tabs.len() - 8;
            tabs.drain(0..drop_n);
        }
        let active = key.to_string();
        st.data.settings.insert("openTabs".into(), json!(tabs));
        st.data.settings.insert("activeTab".into(), json!(active));
        (tabs, active)
    };
    Store::schedule_save(&ctx.store);
    update_active_read_state(app).await;
    broadcast_all(app, "zalo:tabs", &json!({ "openTabs": tabs, "activeTab": active }));
}

async fn add_tab_background(app: &AppHandle, key: &str) {
    let ctx = app.state::<Arc<AppContext>>();
    let payload_opt = {
        let mut st = ctx.store.lock().await;
        let mut tabs = st.open_tabs();
        if tabs.iter().any(|x| x == key) {
            None
        } else {
            tabs.push(key.to_string());
            if tabs.len() > 8 {
                let drop_n = tabs.len() - 8;
                tabs.drain(0..drop_n);
            }
            let active = st.active_tab();
            st.data.settings.insert("openTabs".into(), json!(tabs));
            Some(json!({ "openTabs": tabs, "activeTab": active }))
        }
    };
    if let Some(p) = payload_opt {
        Store::schedule_save(&ctx.store);
        broadcast_all(app, "zalo:tabs", &p);
    }
}

async fn close_thread_tab(app: &AppHandle, key: &str) {
    let ctx = app.state::<Arc<AppContext>>();
    let payload_opt = {
        let mut st = ctx.store.lock().await;
        let mut tabs = st.open_tabs();
        let Some(idx) = tabs.iter().position(|x| x == key) else {
            return;
        };
        tabs.remove(idx);
        let mut active = st.active_tab();
        if active.as_deref() == Some(key) {
            active = if tabs.is_empty() {
                None
            } else {
                Some(tabs[idx.min(tabs.len() - 1)].clone())
            };
        }
        st.data.settings.insert("openTabs".into(), json!(tabs));
        st.data.settings.insert(
            "activeTab".into(),
            active.as_ref().map(|s| json!(s)).unwrap_or(Value::Null),
        );
        Some(json!({ "openTabs": tabs, "activeTab": active }))
    };
    if let Some(p) = payload_opt {
        Store::schedule_save(&ctx.store);
        update_active_read_state(app).await;
        broadcast_all(app, "zalo:tabs", &p);
    }
}

fn apply_backtick_hotkey(app: &AppHandle, enabled: bool) {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    if !enabled {
        return;
    }
    let sc = Shortcut::new(Some(Modifiers::empty()), Code::Backquote);
    let _ = gs.on_shortcut(sc, |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            let a = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                show_chat_window(&a, None, true).await;
            });
        }
    });
}

fn apply_login_item(enabled: bool) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
            REG_SZ,
        };
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
            .encode_utf16()
            .collect();
        let val_name: Vec<u16> = "BongBongChat\0".encode_utf16().collect();
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) == 0 {
                if enabled {
                    if let Ok(exe) = std::env::current_exe() {
                        let cmd = format!("\"{}\" --autostart\0", exe.display());
                        let wide: Vec<u16> = cmd.encode_utf16().collect();
                        let _ = RegSetValueExW(
                            hkey,
                            val_name.as_ptr(),
                            0,
                            REG_SZ,
                            wide.as_ptr() as *const u8,
                            (wide.len() * 2) as u32,
                        );
                    }
                } else {
                    let _ = RegDeleteValueW(hkey, val_name.as_ptr());
                }
                RegCloseKey(hkey);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let (Ok(home), Ok(exe)) = (std::env::var("HOME"), std::env::current_exe()) {
            let plist_dir = std::path::PathBuf::from(home)
                .join("Library")
                .join("LaunchAgents");
            let plist_path = plist_dir.join("BongBongChat.Zalo.plist");
            if enabled {
                let _ = fs::create_dir_all(&plist_dir);
                let content = format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>BongBongChat.Zalo</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>--autostart</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#,
                    exe.display()
                );
                let _ = fs::write(plist_path, content);
            } else {
                let _ = fs::remove_file(plist_path);
            }
        }
    }
}

#[cfg(target_os = "macos")]
async fn ensure_mac_desktop_shortcut(store: &Arc<Mutex<Store>>) {
    if store.lock().await.get_bool("_macDesktopShortcut", false) {
        return;
    }
    if let (Ok(exe), Ok(home)) = (std::env::current_exe(), std::env::var("HOME")) {
        let exe_str = exe.to_string_lossy();
        if let Some(idx) = exe_str.find(".app/") {
            let bundle_path = &exe_str[..idx + 4];
            if !bundle_path.starts_with("/Volumes/") {
                let link = std::path::PathBuf::from(home)
                    .join("Desktop")
                    .join("Danika x TeamPTS - Chatbox.app");
                if !link.exists() {
                    let _ = std::os::unix::fs::symlink(bundle_path, link);
                }
                store
                    .lock()
                    .await
                    .data
                    .settings
                    .insert("_macDesktopShortcut".into(), json!(true));
                Store::schedule_save(store);
            }
        }
    }
}

async fn build_tray_menu(app: &AppHandle) -> Result<Menu<Wry>, tauri::Error> {
    let ctx = app.state::<Arc<AppContext>>();
    let (sync_launch, sync_close, auto_start, hotkey_bt, top_chat) = {
        let st = ctx.store.lock().await;
        (
            st.get_bool("syncLaunch", true),
            st.get_bool("syncClose", true),
            st.get_bool("autoStart", true),
            st.get_bool("hotkeyBacktick", true),
            st.get_bool("alwaysOnTopChat", true),
        )
    };

    let auto_label = if cfg!(target_os = "macos") {
        "Khởi động cùng macOS"
    } else {
        "Khởi động cùng Windows"
    };

    MenuBuilder::new(app)
        .item(&MenuItemBuilder::with_id("open_chat", "Mở cửa sổ chat").build(app)?)
        .item(&MenuItemBuilder::with_id("reset_bubble", "Hiện lại bong bóng").build(app)?)
        .item(&MenuItemBuilder::with_id("open_zalo", "Mở Zalo PC").build(app)?)
        .separator()
        .item(
            &CheckMenuItemBuilder::with_id("sync_launch", "Mở app ⇄ mở Zalo PC")
                .checked(sync_launch)
                .build(app)?,
        )
        .item(
            &CheckMenuItemBuilder::with_id(
                "sync_close",
                "Tắt Zalo PC ⇄ ẩn bong bóng / thoát app tắt Zalo PC",
            )
            .checked(sync_close)
            .build(app)?,
        )
        .item(
            &CheckMenuItemBuilder::with_id("auto_start", auto_label)
                .checked(auto_start)
                .build(app)?,
        )
        .item(
            &CheckMenuItemBuilder::with_id("hotkey_bt", "Phím ` mở cửa sổ chat nhanh")
                .checked(hotkey_bt)
                .build(app)?,
        )
        .item(
            &CheckMenuItemBuilder::with_id("top_chat", "Cửa sổ chat luôn nằm trên")
                .checked(top_chat)
                .build(app)?,
        )
        .separator()
        .item(&MenuItemBuilder::with_id("logout", "Đăng xuất Zalo").build(app)?)
        .item(&MenuItemBuilder::with_id("quit_keep", "Tắt bong bóng (giữ Zalo PC)").build(app)?)
        .item(&MenuItemBuilder::with_id("quit_all", "Thoát cả Zalo PC").build(app)?)
        .build()
}

async fn refresh_tray_menu(app: &AppHandle) {
    if let Ok(menu) = build_tray_menu(app).await {
        let ctx = app.state::<Arc<AppContext>>();
        if let Ok(guard) = ctx.tray.lock() {
            if let Some(ref tr) = *guard {
                let _ = tr.set_menu(Some(menu));
            }
        };
    }
}

async fn handle_menu_action(app: &AppHandle, id: &str) {
    let ctx = app.state::<Arc<AppContext>>();
    match id {
        "open_chat" => show_chat_window(app, None, true).await,
        "reset_bubble" => {
            {
                let mut st = ctx.store.lock().await;
                st.data.settings.insert("bubblePos".into(), Value::Null);
            }
            Store::schedule_save(&ctx.store);
            #[cfg(target_os = "windows")]
            {
                let (wa_x, wa_y, wa_w, wa_h) = get_primary_work_area(app);
                native_bubble::reset_bubble_position((
                    wa_x + wa_w - BUBBLE_SIZE - 8.0,
                    wa_y + (wa_h * 0.35).round(),
                ));
            }
            if let Some(w) = app.get_webview_window("bubble") {
                let _ = w.destroy();
            }
            ensure_bubble_alive(app, false).await;
            broadcast_unread(app).await;
        }
        "open_zalo" => {
            zalo_pc::launch_zalo_pc();
        }
        "sync_launch" => {
            {
                let mut st = ctx.store.lock().await;
                let next = !st.get_bool("syncLaunch", true);
                st.data.settings.insert("syncLaunch".into(), json!(next));
            }
            Store::schedule_save(&ctx.store);
            refresh_tray_menu(app).await;
        }
        "sync_close" => {
            {
                let mut st = ctx.store.lock().await;
                let next = !st.get_bool("syncClose", true);
                st.data.settings.insert("syncClose".into(), json!(next));
            }
            Store::schedule_save(&ctx.store);
            ensure_bubble_alive(app, false).await;
            refresh_tray_menu(app).await;
        }
        "auto_start" => {
            let next = {
                let mut st = ctx.store.lock().await;
                let n = !st.get_bool("autoStart", true);
                st.data.settings.insert("autoStart".into(), json!(n));
                n
            };
            Store::schedule_save(&ctx.store);
            apply_login_item(next);
            refresh_tray_menu(app).await;
        }
        "hotkey_bt" => {
            let next = {
                let mut st = ctx.store.lock().await;
                let n = !st.get_bool("hotkeyBacktick", true);
                st.data.settings.insert("hotkeyBacktick".into(), json!(n));
                n
            };
            Store::schedule_save(&ctx.store);
            apply_backtick_hotkey(app, next);
            refresh_tray_menu(app).await;
        }
        "top_chat" => {
            let next = {
                let mut st = ctx.store.lock().await;
                let n = !st.get_bool("alwaysOnTopChat", true);
                st.data.settings.insert("alwaysOnTopChat".into(), json!(n));
                n
            };
            Store::schedule_save(&ctx.store);
            for lbl in ["chat", "options"] {
                if let Some(w) = app.get_webview_window(lbl) {
                    let _ = w.set_always_on_top(next);
                }
            }
            refresh_tray_menu(app).await;
        }
        "logout" => {
            ctx.zalo.logout().await;
        }
        "quit_keep" => quit_application(app, false).await,
        "quit_all" => quit_application(app, true).await,
        _ => {}
    }
}

async fn quit_application(app: &AppHandle, kill_zalo: bool) {
    let ctx = app.state::<Arc<AppContext>>();
    if ctx.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    ctx.zalo.stop().await;
    let sync_close = {
        let mut st = ctx.store.lock().await;
        let sc = st.get_bool("syncClose", true);
        st.flush_now();
        sc
    };
    if kill_zalo && sync_close {
        zalo_pc::kill_zalo_pc().await;
    }
    app.exit(0);
}

// ---------------- IPC Commands cho window.bb ----------------

#[tauri::command]
async fn bb_invoke(app: AppHandle, channel: String, args: Vec<Value>) -> Result<Value, String> {
    let ctx = app.state::<Arc<AppContext>>();
    match channel.as_str() {
        "state:get" => {
            let status = ctx.zalo.status.lock().await.clone();
            let msg = ctx.zalo.status_msg.lock().await.clone();
            let qr = ctx.zalo.qr.lock().await.clone();
            let labels = ctx.zalo.labels.lock().await.clone();
            let threads = ctx.zalo.list_threads().await;
            let unread_list = ctx.zalo.unread_threads_filtered().await;
            let total: u64 = unread_list
                .iter()
                .map(|t| t.get("unread").and_then(|v| v.as_u64()).unwrap_or(0))
                .sum();
            let top = unread_list.first().cloned().unwrap_or(Value::Null);
            let (me, settings) = {
                let st = ctx.store.lock().await;
                (st.data.me.clone(), st.data.settings.clone())
            };
            Ok(json!({
                "status": status,
                "message": msg,
                "qr": qr,
                "me": me,
                "settings": settings,
                "labels": labels,
                "threads": threads,
                "unread": { "total": total, "top": top, "me": me },
            }))
        }
        "login:qr" => {
            let z = Arc::clone(&ctx.zalo);
            tokio::spawn(async move {
                z.start_qr_login().await;
            });
            Ok(Value::Null)
        }
        "login:retry" => {
            ctx.zalo.reconnect_now();
            Ok(Value::Null)
        }
        "logout" => {
            ctx.zalo.logout().await;
            Ok(Value::Null)
        }
        "threads:list" => Ok(Value::Array(ctx.zalo.list_threads().await)),
        "messages:get" => {
            let key = args.first().and_then(|v| v.as_str()).unwrap_or("");
            Ok(Value::Array(ctx.zalo.get_messages(key).await))
        }
        "thread:open" => {
            if let Some(key) = args.first().and_then(|v| v.as_str()) {
                open_thread_tab(&app, key).await;
            }
            Ok(Value::Null)
        }
        "tab:close" => {
            if let Some(key) = args.first().and_then(|v| v.as_str()) {
                close_thread_tab(&app, key).await;
            }
            Ok(Value::Null)
        }
        "chat:closeActiveOrHide" => {
            let active_opt = {
                let st = ctx.store.lock().await;
                let a = st.active_tab();
                let tabs = st.open_tabs();
                a.filter(|k| tabs.contains(k))
            };
            if let Some(k) = active_opt {
                close_thread_tab(&app, &k).await;
            } else {
                hide_chat_window(&app).await;
            }
            Ok(Value::Null)
        }
        "chat:toggleLabels" => {
            let hidden = {
                let mut st = ctx.store.lock().await;
                let next = !st.get_bool("labelsHidden", false);
                st.data.settings.insert("labelsHidden".into(), json!(next));
                next
            };
            Store::schedule_save(&ctx.store);
            if let Some(cw) = app.get_webview_window("chat") {
                emit_to_window(&cw, "chat:labelsHidden", &json!(hidden));
            }
            Ok(Value::Null)
        }
        "send" => {
            let key = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let text = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
            ctx.zalo.send_text(key, text).await
        }
        "send:images" => {
            let key = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let text = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
            let imgs: Vec<PasteImageInput> = args
                .get(2)
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            ctx.zalo.send_images(key, text, imgs).await?;
            Ok(Value::Null)
        }
        "options:open" => {
            let a = app.clone();
            tauri::async_runtime::spawn(async move {
                toggle_options_window(&a).await;
            });
            Ok(Value::Null)
        }
        "options:close" => {
            let a = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(ow) = a.get_webview_window("options") {
                    let _ = ow.destroy();
                }
            });
            Ok(Value::Null)
        }
        "qr:list" => {
            let st = ctx.store.lock().await;
            Ok(st
                .data
                .settings
                .get("quickReplies")
                .cloned()
                .unwrap_or_else(default_quick_replies))
        }
        "qr:save" => {
            let raw_list = args.first().and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let mut clean = Vec::new();
            for item in raw_list {
                let k = item.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
                let t = item.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if !k.is_empty() && !t.is_empty() {
                    let norm_k = if k.starts_with('/') {
                        k.to_string()
                    } else {
                        format!("/{}", k)
                    };
                    clean.push(json!({ "key": norm_k, "text": t }));
                }
            }
            let val = Value::Array(clean);
            ctx.store
                .lock()
                .await
                .data
                .settings
                .insert("quickReplies".into(), val.clone());
            Store::schedule_save(&ctx.store);
            broadcast_all(&app, "settings:quickReplies", &val);
            Ok(val)
        }
        "theme:set" => {
            let dark = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            ctx.store
                .lock()
                .await
                .data
                .settings
                .insert("darkMode".into(), json!(dark));
            Store::schedule_save(&ctx.store);
            let theme = if dark { Theme::Dark } else { Theme::Light };
            for lbl in ["chat", "options"] {
                if let Some(w) = app.get_webview_window(lbl) {
                    let _ = w.set_theme(Some(theme));
                }
            }
            broadcast_all(&app, "settings:theme", &json!(dark));
            Ok(Value::Null)
        }
        "react" => {
            let key = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let mid = args.get(1).and_then(|v| v.as_str()).unwrap_or("");
            let reactors = ctx.zalo.react_heart(key, mid).await?;
            Ok(json!(reactors))
        }
        "users:get" => {
            let uids: Vec<String> = args
                .first()
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            Ok(ctx.zalo.get_users(uids).await)
        }
        "thread:pin" => {
            let key = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let pinned = ctx.zalo.toggle_pin(key).await?;
            Ok(json!(pinned))
        }
        "stickers:detail" => {
            let ids: Vec<i64> = args
                .first()
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let list = ctx.zalo.sticker_details(ids).await;
            Ok(serde_json::to_value(list).unwrap_or(json!([])))
        }
        "stickers:search" => {
            let kw = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let list = ctx.zalo.search_stickers(kw).await;
            Ok(serde_json::to_value(list).unwrap_or(json!([])))
        }
        "stickers:recent" => {
            let st = ctx.store.lock().await;
            Ok(st
                .data
                .settings
                .get("recentStickers")
                .cloned()
                .unwrap_or_else(|| json!([])))
        }
        "send:sticker" => {
            let key = args.first().and_then(|v| v.as_str()).unwrap_or("");
            let s: StickerRef = serde_json::from_value(args.get(1).cloned().unwrap_or(Value::Null))
                .map_err(|e| format!("Dữ liệu sticker lỗi: {}", e))?;
            ctx.zalo.send_sticker(key, s).await?;
            Ok(Value::Null)
        }
        "open:url" => {
            if let Some(url) = args.first().and_then(|v| v.as_str()) {
                if url.starts_with("http://") || url.starts_with("https://") {
                    zalo_pc::open_external_url(url);
                }
            }
            Ok(Value::Null)
        }
        "settings:set" => {
            let mut has_sel = false;
            let mut has_others = false;
            if let Some(obj) = args.first().and_then(|v| v.as_object()) {
                has_sel = obj.contains_key("selectedLabels");
                has_others = obj.contains_key("showOthers");
                let mut st = ctx.store.lock().await;
                for (k, v) in obj {
                    st.data.settings.insert(k.clone(), v.clone());
                }
            }
            Store::schedule_save(&ctx.store);
            if has_others {
                let list = ctx.zalo.list_threads().await;
                broadcast_all(&app, "zalo:threads", &Value::Array(list));
            }
            if has_sel || has_others {
                broadcast_unread(&app).await;
            }
            Ok(Value::Null)
        }
        "zalo:openPc" => {
            let key_opt = args.first().and_then(|v| v.as_str()).filter(|s| !s.is_empty());
            if let Some(k) = key_opt {
                let deep = format!("zalo://conversation?id={}", urlencoding::encode(k));
                if !zalo_pc::open_external_url(&deep) {
                    zalo_pc::launch_zalo_pc();
                }
                hide_chat_window(&app).await;
            } else {
                zalo_pc::launch_zalo_pc();
            }
            Ok(Value::Null)
        }
        "chat:hide" => {
            hide_chat_window(&app).await;
            Ok(Value::Null)
        }
        _ => Ok(Value::Null),
    }
}

#[tauri::command]
async fn bb_send(app: AppHandle, channel: String, payload: Option<Value>) -> Result<(), String> {
    let ctx = app.state::<Arc<AppContext>>();
    match channel.as_str() {
        "bubble:click" => {
            toggle_chat_from_bubble(&app).await;
        }
        "bubble:close" => {
            quit_application(&app, false).await;
        }
        "bubble:move" => {
            if let (Some(p), Some(w)) = (payload, app.get_webview_window("bubble")) {
                let x = p.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let y = p.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                ctx.dragging_bubble.store(true, Ordering::SeqCst);
                ctx.last_drag_ms.store(now_ms(), Ordering::SeqCst);
                let _ = w.set_position(Position::Logical(LogicalPosition::new(x.round(), y.round())));
            }
        }
        "bubble:dragEnd" => {
            ctx.dragging_bubble.store(false, Ordering::SeqCst);
            if let Some(w) = app.get_webview_window("bubble") {
                snap_bubble_window(&app, &w).await;
            }
        }
        "bubble:menu" => {
            if let Some(w) = app.get_webview_window("bubble") {
                if let Ok(popup) = MenuBuilder::new(&app)
                    .item(&MenuItemBuilder::with_id("open_chat", "Mở cửa sổ chat").build(&app).unwrap())
                    .item(&MenuItemBuilder::with_id("open_zalo", "Mở Zalo PC").build(&app).unwrap())
                    .separator()
                    .item(
                        &MenuItemBuilder::with_id("quit_keep", "Tắt bong bóng (giữ Zalo PC)")
                            .build(&app)
                            .unwrap(),
                    )
                    .item(&MenuItemBuilder::with_id("quit_all", "Thoát cả Zalo PC").build(&app).unwrap())
                    .build()
                {
                    let _ = w.popup_menu(&popup);
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_or_notify_single_instance(is_options: bool) -> Option<TcpListener> {
    match TcpListener::bind(SINGLE_INSTANCE_ADDR) {
        Ok(listener) => {
            let _ = listener.set_nonblocking(true);
            Some(listener)
        }
        Err(_) => {
            if let Ok(mut stream) = TcpStream::connect_timeout(
                &SINGLE_INSTANCE_ADDR.parse().unwrap(),
                Duration::from_millis(500),
            ) {
                let cmd = if is_options { "OPTIONS\n" } else { "SHOW\n" };
                let _ = stream.write_all(cmd.as_bytes());
            }
            None
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let is_autostart = args.iter().any(|a| a == "--autostart");
    let is_options = args.iter().any(|a| a == "--options");

    let Some(instance_listener) = check_or_notify_single_instance(is_options) else {
        log_line("Đã có một phiên bản Rust đang chạy -> đánh thức cửa sổ và thoát");
        return;
    };

    #[cfg(target_os = "windows")]
    {
        if std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_err() {
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", WEBVIEW2_BROWSER_ARGS);
        }
    }

    log_line(&format!("start rust-tauri v2.0.0 args={}", args.join(" ")));

    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![bb_invoke, bb_send])
        .on_menu_event(|app, event| {
            let id = event.id().as_ref().to_string();
            let a = app.clone();
            tauri::async_runtime::spawn(async move {
                handle_menu_action(&a, &id).await;
            });
        })
        .setup(move |app| {
            let app_handle = app.handle().clone();
            let store = Store::load_new();

            let ah_evt = app_handle.clone();
            let zalo = ZaloService::new(
                Arc::clone(&store),
                Arc::new(move |channel, payload| {
                    let a = ah_evt.clone();
                    let ch = channel.to_string();
                    let pl = payload.clone();
                    tauri::async_runtime::spawn(async move {
                        handle_zalo_event(&a, &ch, pl).await;
                    });
                }),
            );

            let ctx = Arc::new(AppContext {
                store: Arc::clone(&store),
                zalo: Arc::clone(&zalo),
                tray: std::sync::Mutex::new(None),
                is_autostart,
                quitting: AtomicBool::new(false),
                zalo_pc_running: AtomicI64::new(-1),
                dragging_bubble: AtomicBool::new(false),
                last_drag_ms: AtomicI64::new(0),
                last_chat_blur_ms: AtomicI64::new(0),
                chat_hidden_since_ms: AtomicI64::new(0),
            });
            app.manage(Arc::clone(&ctx));

            // Lắng nghe tín hiệu mở lại từ single-instance
            let ah_inst = app_handle.clone();
            std::thread::spawn(move || loop {
                match instance_listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut s = String::new();
                        let _ = stream.read_to_string(&mut s);
                        let a = ah_inst.clone();
                        tauri::async_runtime::spawn(async move {
                            if s.contains("OPTIONS") {
                                toggle_options_window(&a).await;
                            } else {
                                ensure_bubble_alive(&a, true).await;
                                show_chat_window(&a, None, true).await;
                            }
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(500)),
                }
            });

            // Khởi tạo khay hệ thống (System Tray)
            let tray_img = if cfg!(target_os = "macos") {
                Image::from_bytes(include_bytes!("../icons/32x32.png"))
            } else {
                Image::from_bytes(include_bytes!("../icons/tray.ico"))
            };
            if let Ok(img) = tray_img {
                let ah_tray = app_handle.clone();
                if let Ok(tray) = TrayIconBuilder::new()
                    .icon(img)
                    .tooltip("Danika x TeamPTS - Chatbox")
                    .show_menu_on_left_click(false)
                    .on_tray_icon_event(move |_tr, evt| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = evt
                        {
                            let a = ah_tray.clone();
                            tauri::async_runtime::spawn(async move {
                                show_chat_window(&a, None, true).await;
                            });
                        }
                    })
                    .build(app)
                {
                    *ctx.tray.lock().unwrap() = Some(tray);
                }
            }

            // Khởi động bất đồng bộ toàn bộ dịch vụ nền
            let ah_boot = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                let c = ah_boot.state::<Arc<AppContext>>();
                let (auto_start, hotkey_bt) = {
                    let st = c.store.lock().await;
                    (
                        st.get_bool("autoStart", true),
                        st.get_bool("hotkeyBacktick", true),
                    )
                };
                apply_login_item(auto_start);
                #[cfg(target_os = "macos")]
                ensure_mac_desktop_shortcut(&c.store).await;
                apply_backtick_hotkey(&ah_boot, hotkey_bt);
                refresh_tray_menu(&ah_boot).await;
                create_bubble_window(&ah_boot).await;

                if is_options {
                    toggle_options_window(&ah_boot).await;
                }

                // 1. Theo dõi tiến trình Zalo PC (3s/lần, cần 2 lần false liên tiếp mới ẩn)
                let ah_watch = ah_boot.clone();
                tokio::spawn(async move {
                    let mut miss_count = 0u32;
                    let mut prev_state: i64 = -1;
                    loop {
                        if let Some(now) = zalo_pc::is_zalo_running().await {
                            let effective = if !now && prev_state == 1 {
                                miss_count += 1;
                                if miss_count < 2 {
                                    true
                                } else {
                                    false
                                }
                            } else {
                                miss_count = 0;
                                now
                            };
                            let val = if effective { 1 } else { 0 };
                            if val != prev_state {
                                let initial = prev_state == -1;
                                prev_state = val;
                                let cx = ah_watch.state::<Arc<AppContext>>();
                                cx.zalo_pc_running.store(val, Ordering::SeqCst);
                                if !effective && initial && !cx.is_autostart {
                                    if cx.store.lock().await.get_bool("syncLaunch", true) {
                                        zalo_pc::launch_zalo_pc();
                                    }
                                }
                                ensure_bubble_alive(&ah_watch, false).await;
                                if !effective && cx.store.lock().await.get_bool("syncClose", true) {
                                    hide_chat_window(&ah_watch).await;
                                }
                            }
                        }
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                });

                // 2. Watchdog 4s: tự phục hồi bong bóng + tự ngủ đông (destroy) cửa sổ chat sau 60s ẩn để tiết kiệm RAM
                let ah_dog = ah_boot.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(4)).await;
                        ensure_bubble_alive(&ah_dog, false).await;

                        let cx = ah_dog.state::<Arc<AppContext>>();
                        let hidden_since = cx.chat_hidden_since_ms.load(Ordering::SeqCst);
                        if hidden_since > 0 && (now_ms() - hidden_since) >= CHAT_HIBERNATE_MS {
                            let st_zalo = cx.zalo.status.lock().await.clone();
                            // Không huỷ cửa sổ khi đang chờ người dùng quét mã QR
                            if st_zalo == "connected" {
                                if let Some(cw) = ah_dog.get_webview_window("chat") {
                                    if !cw.is_visible().unwrap_or(false) {
                                        let _ = cw.destroy();
                                        cx.chat_hidden_since_ms.store(0, Ordering::SeqCst);
                                        log_line("[ram] Đã ngủ đông WebView cửa sổ chat để giải phóng RAM");
                                    }
                                }
                            }
                        }
                    }
                });

                // 3. Khởi động kết nối Zalo
                c.zalo.start_background();
            });

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Lỗi khởi chạy ứng dụng Tauri")
        .run(|_app, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                let ctx = _app.state::<Arc<AppContext>>();
                if !ctx.quitting.load(Ordering::SeqCst) {
                    // Giữ tiến trình sống khi đóng hết cửa sổ phụ (options / hibernate chat)
                    api.prevent_exit();
                }
            }
        });
}

async fn handle_zalo_event(app: &AppHandle, channel: &str, payload: Value) {
    let ctx = app.state::<Arc<AppContext>>();
    match channel {
        "zalo:state" => {
            let status = payload.get("status").and_then(|v| v.as_str()).unwrap_or("");
            log_line(&format!(
                "zalo state {} {}",
                status,
                payload.get("message").and_then(|v| v.as_str()).unwrap_or("")
            ));
            #[cfg(target_os = "windows")]
            {
                native_bubble::update_bubble_state(Some(status), None, None, None, false);
            }
            broadcast_all(app, "zalo:state", &payload);
            broadcast_unread(app).await;
            if status == "logged_out" || status == "kicked" {
                let z_run = ctx.zalo_pc_running.load(Ordering::SeqCst) == 1;
                if !ctx.is_autostart || z_run {
                    show_chat_window(app, None, true).await;
                }
            }
        }
        "zalo:message" => {
            let key = payload.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let is_old = payload.get("isOld").and_then(|v| v.as_bool()).unwrap_or(false);
            let is_self = payload
                .get("msg")
                .and_then(|m| m.get("isSelf"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let thread_val = payload.get("thread").cloned().unwrap_or(Value::Null);

            broadcast_all(app, "zalo:message", &payload);
            broadcast_unread(app).await;

            let active = ctx.zalo.active_key.lock().await.clone();
            if !is_old
                && !is_self
                && active.as_deref() != Some(key.as_str())
                && ctx.zalo.is_allowed_by_labels(&key).await
            {
                #[cfg(target_os = "windows")]
                {
                    let tname = thread_val.get("name").and_then(|v| v.as_str());
                    let tava = thread_val.get("avatar").and_then(|v| v.as_str());
                    native_bubble::update_bubble_state(None, None, tname, tava, true);
                }
                if let Some(bw) = app.get_webview_window("bubble") {
                    emit_to_window(&bw, "bubble:ping", &thread_val);
                }
                if let Some(cw) = app.get_webview_window("chat") {
                    if cw.is_visible().unwrap_or(false) && !cw.is_minimized().unwrap_or(false) {
                        add_tab_background(app, &key).await;
                    }
                }
            }
        }
        "zalo:thread" => {
            broadcast_all(app, "zalo:thread", &payload);
            broadcast_unread(app).await;
        }
        "zalo:labels" => {
            broadcast_all(app, "zalo:labels", &payload);
            broadcast_unread(app).await;
        }
        "zalo:others_internal" => {
            if let Some(keys) = payload.as_array() {
                let show_others = ctx.store.lock().await.get_bool("showOthers", false);
                if !show_others {
                    let open_tabs = ctx.store.lock().await.open_tabs();
                    for k_val in keys {
                        if let Some(k) = k_val.as_str() {
                            if open_tabs.iter().any(|t| t == k) {
                                close_thread_tab(app, k).await;
                            }
                        }
                    }
                }
            }
            let list = ctx.zalo.list_threads().await;
            broadcast_all(app, "zalo:threads", &Value::Array(list));
            broadcast_unread(app).await;
        }
        "zalo:threads" | "zalo:users" | "zalo:reaction" => {
            broadcast_all(app, channel, &payload);
        }
        _ => {
            broadcast_all(app, channel, &payload);
        }
    }
}
