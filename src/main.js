// Tiến trình chính: bong bóng, cửa sổ chat, khay hệ thống, đồng bộ với Zalo PC
const path = require("path");
const { app, BrowserWindow, ipcMain, screen, Tray, Menu, nativeImage, Notification, globalShortcut, shell, nativeTheme, powerMonitor } = require("electron");
const { Store } = require("./store");
const { ZaloService } = require("./zalo");
const { ZaloPcWatcher } = require("./zaloPc");

const BUBBLE_SIZE = 66; // thiết kế gốc 84px, hiện dùng 66px
const IS_MAC = process.platform === "darwin";
let isAutostart = process.argv.includes("--autostart");
// bản cài (.exe) và bản chạy thử dùng chung một thư mục dữ liệu -> giữ phiên đăng nhập, tin nhắn, cài đặt
app.setPath("userData", path.join(app.getPath("appData"), "bong-bong-chat"));

// ghi log ra file để dễ kiểm tra lỗi (userData/app.log)
const _logFile = path.join(app.getPath("userData"), "app.log");
function logLine(...a) {
  try {
    require("fs").mkdirSync(path.dirname(_logFile), { recursive: true });
    require("fs").appendFileSync(_logFile, `[${new Date().toISOString()}] ${a.map((x) => (x instanceof Error ? x.stack : typeof x === "string" ? x : JSON.stringify(x))).join(" ")}\n`);
  } catch {}
}
for (const lvl of ["log", "warn", "error"]) {
  const orig = console[lvl].bind(console);
  console[lvl] = (...a) => (orig(...a), logLine(lvl.toUpperCase(), ...a));
}
process.on("uncaughtException", (e) => console.error("uncaught", e));
process.on("unhandledRejection", (e) => console.error("unhandledRejection", e));
console.log("start", process.argv.join(" "));

if (!app.requestSingleInstanceLock()) {
  console.log("Đã có một phiên bản đang chạy -> thoát");
  app.quit();
  process.exit(0);
}
app.setAppUserModelId("BongBongChat.Zalo");

let store, zalo, watcher, tray;
let bubbleWin = null;
let chatWin = null;
let optionsWin = null;
let quitting = false;
let zaloPcRunning = null; // null = chưa kiểm tra xong
let lastChatBlur = 0;
let draggingBubble = false;
let dragResetTimer = null;

// logo: Windows dùng favicon.ico (nét ở cỡ nhỏ cho cửa sổ/khay); macOS dùng icon.png
const ICON = path.join(__dirname, "..", "assets", IS_MAC ? "icon.png" : "favicon.ico");

// ---------------- Windows ----------------
function createBubble() {
  const wa = screen.getPrimaryDisplay().workArea;
  const pos = store.settings.bubblePos || { x: wa.x + wa.width - BUBBLE_SIZE - 8, y: wa.y + Math.round(wa.height * 0.35) };
  bubbleWin = new BrowserWindow({
    width: BUBBLE_SIZE,
    height: BUBBLE_SIZE,
    x: pos.x,
    y: pos.y,
    frame: false,
    transparent: true,
    resizable: false,
    maximizable: false,
    minimizable: false,
    fullscreenable: false,
    skipTaskbar: true,
    alwaysOnTop: true,
    hasShadow: false,
    show: false,
    webPreferences: { preload: path.join(__dirname, "preload.js"), contextIsolation: true },
  });
  bubbleWin.setAlwaysOnTop(true, "screen-saver");
  bubbleWin.setVisibleOnAllWorkspaces(true);
  bubbleWin.loadFile(path.join(__dirname, "renderer", "bubble.html"));
  snapBubble(); // bám lại mép màn hình (phòng khi kích thước/màn hình thay đổi)
  // phần hiển thị bị crash/treo -> tự tải lại để bong bóng không "biến mất"
  bubbleWin.webContents.on("render-process-gone", (_e, d) => {
    console.error("[bubble] renderer gone", d);
    if (!quitting) setTimeout(() => bubbleWin && !bubbleWin.isDestroyed() && bubbleWin.reload(), 500);
  });
  bubbleWin.webContents.on("unresponsive", () => {
    console.error("[bubble] unresponsive -> reload");
    bubbleWin?.webContents.forcefullyCrashRenderer();
  });
  bubbleWin.webContents.on("did-finish-load", () => broadcastUnread());
  // Windows Win+D (Show Desktop) có thể thu nhỏ cả cửa sổ skipTaskbar -> tự khôi phục ngay
  bubbleWin.on("minimize", () => {
    if (!quitting) setTimeout(() => ensureBubbleAlive(), 80);
  });
  bubbleWin.on("hide", () => {
    if (!quitting && shouldShowBubble()) setTimeout(() => ensureBubbleAlive(), 150);
  });
  bubbleWin.on("closed", () => (bubbleWin = null));
}

// 2cm ≈ 0.787 inch × 96 DIP/inch ≈ 76 DIP (Electron dùng đơn vị DIP nên không phụ thuộc mức scale Windows)
const SNAP_DISTANCE = 76;
const EDGE_MARGIN = 6;

/** Thả bong bóng: cách mép < 2cm thì tự dính vào mép đó, xa hơn thì để tự do (chỉ giữ trong màn hình) */
function snapBubble() {
  if (!bubbleWin) return;
  bubbleWin.setSize(BUBBLE_SIZE, BUBBLE_SIZE);
  const b = bubbleWin.getBounds();
  const wa = screen.getDisplayMatching(b).workArea;
  const minX = wa.x + EDGE_MARGIN;
  const maxX = wa.x + wa.width - b.width - EDGE_MARGIN;
  const minY = wa.y + EDGE_MARGIN;
  const maxY = wa.y + wa.height - b.height - EDGE_MARGIN;
  let x = Math.min(Math.max(b.x, minX), maxX);
  let y = Math.min(Math.max(b.y, minY), maxY);
  if (x - minX < SNAP_DISTANCE) x = minX;
  else if (maxX - x < SNAP_DISTANCE) x = maxX;
  if (y - minY < SNAP_DISTANCE) y = minY;
  else if (maxY - y < SNAP_DISTANCE) y = maxY;
  bubbleWin.setPosition(Math.round(x), Math.round(y));
  store.setSettings({ bubblePos: { x: Math.round(x), y: Math.round(y) } });
}

function createChat() {
  chatWin = new BrowserWindow({
    width: 460,
    height: 760,
    minWidth: 360,
    minHeight: 480,
    show: false,
    title: "Danika x TeamPTS - Chatbox",
    icon: ICON,
    autoHideMenuBar: true,
    alwaysOnTop: !!store.settings.alwaysOnTopChat,
    webPreferences: { preload: path.join(__dirname, "preload.js"), contextIsolation: true, spellcheck: false },
  });
  chatWin.setMenu(null);
  chatWin.loadFile(path.join(__dirname, "renderer", "chat.html"));
  // mọi link http(s) luôn mở bằng trình duyệt mặc định, không mở trong cửa sổ chat
  chatWin.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https?:\/\//i.test(url)) shell.openExternal(url);
    return { action: "deny" };
  });
  chatWin.webContents.on("will-navigate", (e, url) => {
    if (!url.startsWith("file:")) {
      e.preventDefault();
      if (/^https?:\/\//i.test(url)) shell.openExternal(url);
    }
  });
  chatWin.webContents.on("console-message", (e) => {
    if (e.level === "error" || e.level === "warning" || e.level >= 2) console.warn("[chat]", e.message, e.sourceId || "", e.lineNumber || "");
  });
  chatWin.webContents.on("render-process-gone", (_e, d) => {
    console.error("[chat] renderer gone", d);
    if (!quitting) setTimeout(() => chatWin && !chatWin.isDestroyed() && chatWin.reload(), 500);
  });
  // phím tắt trong cửa sổ chat: Esc = ẩn, Ctrl+Tab / Ctrl+Shift+Tab = đổi hội thoại
  chatWin.webContents.on("before-input-event", (e, input) => {
    if (input.type !== "keyDown") return;
    if (input.key === "Escape" && !input.control && !input.alt && !input.meta) {
      e.preventDefault();
      hideChat();
    } else if (input.key === "Tab" && input.control) {
      e.preventDefault();
      chatWin.webContents.send("chat:cycle", input.shift ? -1 : 1);
    } else if (input.key === "Tab" && !input.alt && !input.meta) {
      // Tab: ẩn/hiện khu vực "Thẻ phân loại"
      e.preventDefault();
      store.setSettings({ labelsHidden: !store.settings.labelsHidden });
      chatWin.webContents.send("chat:labelsHidden", store.settings.labelsHidden);
    } else if (input.control && !input.alt && (input.code === "KeyQ" || input.key.toLowerCase() === "q")) {
      // Ctrl+Q: mở/đóng danh sách hội thoại (giống bấm nút ☰)
      e.preventDefault();
      chatWin.webContents.send("chat:toggleList");
    } else if ((input.control || (IS_MAC && input.meta)) && !input.alt && (input.code === "KeyW" || input.key.toLowerCase() === "w")) {
      // Ctrl+W (hoặc Cmd+W trên macOS): đóng tab hội thoại đang chọn (hết tab thì ẩn cửa sổ)
      e.preventDefault();
      const s = store.settings;
      if (s.activeTab && s.openTabs.includes(s.activeTab)) closeTab(s.activeTab);
      else hideChat();
    }
  });
  chatWin.on("close", (e) => {
    if (!quitting) {
      e.preventDefault();
      hideChat();
    }
  });
  chatWin.on("show", () => updateActive());
  chatWin.on("hide", () => updateActive());
  chatWin.on("focus", () => updateActive());
  chatWin.on("blur", () => {
    lastChatBlur = Date.now();
    updateActive();
  });
  chatWin.on("closed", () => (chatWin = null));
}

function updateActive() {
  // chỉ tính là "đã đọc" khi cửa sổ chat đang được focus (hiện nền thì vẫn giữ badge trên bong bóng)
  const visible = chatWin && chatWin.isVisible() && !chatWin.isMinimized() && chatWin.isFocused();
  zalo.activeKey = visible ? store.settings.activeTab : null;
  if (zalo.activeKey) zalo.markRead(zalo.activeKey);
  broadcastUnread();
}

function positionChatNearBubble() {
  if (!bubbleWin || !chatWin) return;
  const b = bubbleWin.getBounds();
  const [w, h] = chatWin.getSize();
  const wa = screen.getDisplayMatching(b).workArea;
  const onRight = b.x + b.width / 2 > wa.x + wa.width / 2;
  let x = onRight ? b.x - w - 8 : b.x + b.width + 8;
  let y = Math.min(Math.max(b.y - 40, wa.y), wa.y + wa.height - h);
  x = Math.min(Math.max(x, wa.x), wa.x + wa.width - w);
  chatWin.setPosition(Math.round(x), Math.round(y));
}

function showChat(key, { focus = true } = {}) {
  ensureBubbleAlive();
  if (!chatWin) createChat();
  if (key) openThread(key);
  if (!chatWin.isVisible()) positionChatNearBubble();
  if (chatWin.isMinimized()) chatWin.restore();
  if (focus) {
    chatWin.show();
    chatWin.focus();
  } else {
    chatWin.showInactive(); // không giành bàn phím của app đang dùng
  }
}

/** Phím ` : mở cửa sổ chat nhanh (hoặc đưa lên và focus nếu đang mở) */
function applyHotkey() {
  globalShortcut.unregisterAll();
  if (store.settings.hotkeyBacktick === false) return;
  const ok = globalShortcut.register("`", () => showChat());
  if (!ok) console.warn("Không đăng ký được phím ` (app khác đang dùng)");
}

/** Mở Zalo PC đúng hội thoại (Zalo PC hỗ trợ zalo://conversation?id=...) */
function openInZaloPc(key) {
  if (!key) return watcher.launch();
  const url = `zalo://conversation?id=${encodeURIComponent(key)}`;
  console.log("open in Zalo PC", url);
  shell.openExternal(url).catch((e) => {
    console.warn("openExternal lỗi", e?.message);
    watcher.launch();
  });
  hideChat();
}

/** Đóng một tab; nếu là tab đang xem thì chuyển sang tab bên cạnh */
function closeTab(key) {
  const s = store.settings;
  const idx = s.openTabs.indexOf(key);
  if (idx === -1) return;
  s.openTabs.splice(idx, 1);
  if (s.activeTab === key) s.activeTab = s.openTabs[Math.min(idx, s.openTabs.length - 1)] || null;
  store.save();
  updateActive();
  send("zalo:tabs", { openTabs: s.openTabs, activeTab: s.activeTab });
}

/** Thêm hội thoại vào thanh tab mà không đổi tab đang xem */
function addTab(key) {
  const s = store.settings;
  if (s.openTabs.includes(key)) return;
  s.openTabs.push(key);
  if (s.openTabs.length > 8) s.openTabs.splice(0, s.openTabs.length - 8);
  store.save();
  send("zalo:tabs", { openTabs: s.openTabs, activeTab: s.activeTab });
}

function hideChat() {
  chatWin?.hide();
}

function toggleChat() {
  // bấm bong bóng làm cửa sổ chat mất focus -> nếu vừa mất focus (<400ms) nghĩa là nó đang được dùng -> ẩn
  const open = chatWin && chatWin.isVisible() && !chatWin.isMinimized();
  if (open && (chatWin.isFocused() || Date.now() - lastChatBlur < 400)) return hideChat();
  // mở đúng hội thoại có tin mới nhất (trong thẻ đang lọc)
  const top = unreadThreads()[0];
  showChat(top ? top.key : undefined);
}

/** Các hội thoại thuộc thẻ phân loại đang chọn (null = không lọc) */
function allowedKeys() {
  const sel = store.settings.selectedLabels || [];
  if (!sel.length) return null;
  const set = new Set();
  for (const l of zalo.labels || []) if (sel.includes(l.id)) l.conversations.forEach((k) => set.add(k));
  return set;
}

function isAllowed(key) {
  const a = allowedKeys();
  return !a || a.has(key);
}

function unreadThreads() {
  const a = allowedKeys();
  return zalo.listThreads().filter((t) => t.unread > 0 && (!a || a.has(t.key)));
}

function shouldShowBubble() {
  if (quitting || zaloPcRunning === null) return false;
  return zaloPcRunning || !store.settings.syncClose;
}

function isBubbleOnScreen(b) {
  const cx = b.x + b.width / 2;
  const cy = b.y + b.height / 2;
  return screen.getAllDisplays().some((d) => {
    const w = d.workArea;
    return cx >= w.x && cx <= w.x + w.width && cy >= w.y && cy <= w.y + w.height;
  });
}

/** Tự phục hồi bong bóng nếu bị Win+D ẩn, trôi khỏi màn hình, mất lớp trong suốt sau khi ngủ/khoá máy */
function ensureBubbleAlive({ reload = false } = {}) {
  if (!store || draggingBubble || !shouldShowBubble()) return;
  if (!bubbleWin || bubbleWin.isDestroyed()) {
    createBubble();
    bubbleWin.webContents.once("did-finish-load", () => {
      if (shouldShowBubble()) bubbleWin.showInactive();
      broadcastUnread();
    });
    return;
  }
  if (bubbleWin.isMinimized()) bubbleWin.restore();
  const b = bubbleWin.getBounds();
  if (b.width !== BUBBLE_SIZE || b.height !== BUBBLE_SIZE || !isBubbleOnScreen(b)) {
    snapBubble();
  }
  if (!bubbleWin.isVisible()) {
    bubbleWin.showInactive();
  }
  bubbleWin.setAlwaysOnTop(true, "screen-saver");
  if (reload) {
    bubbleWin.webContents.reload();
  }
}

function refreshBubbleVisibility() {
  if (!bubbleWin || zaloPcRunning === null) return;
  if (shouldShowBubble()) {
    ensureBubbleAlive();
  } else {
    bubbleWin.hide();
    hideChat();
  }
}

// ---------------- Broadcast ----------------
/** Tạo lại cửa sổ bong bóng, đưa về vị trí mặc định (khi bị mất / lỗi hiển thị) */
function resetBubble() {
  store.setSettings({ bubblePos: null });
  if (bubbleWin && !bubbleWin.isDestroyed()) bubbleWin.destroy();
  createBubble();
  bubbleWin.webContents.once("did-finish-load", () => {
    bubbleWin.showInactive();
    broadcastUnread();
  });
}
function send(channel, payload) {
  for (const w of [bubbleWin, chatWin, optionsWin]) {
    if (w && !w.isDestroyed()) w.webContents.send(channel, payload);
  }
}

function broadcastUnread() {
  // chỉ đếm tin trong thẻ đang lọc, hội thoại khác bị ẩn khỏi bong bóng
  const threads = unreadThreads();
  const total = threads.reduce((s, t) => s + t.unread, 0);
  send("zalo:unread", {
    total,
    top: threads[0] || null,
    me: store.data.me,
  });
  tray?.setToolTip(total ? `Danika x TeamPTS - ${total} tin chưa đọc` : "Danika x TeamPTS - Chatbox");
}

function openThread(key) {
  const s = store.settings;
  if (!s.openTabs.includes(key)) s.openTabs.push(key);
  if (s.openTabs.length > 8) s.openTabs.splice(0, s.openTabs.length - 8);
  s.activeTab = key;
  store.save();
  updateActive();
  send("zalo:tabs", { openTabs: s.openTabs, activeTab: s.activeTab });
}

// ---------------- Cửa sổ Option (bánh răng) ----------------
function openOptions() {
  if (optionsWin && !optionsWin.isDestroyed()) {
    optionsWin.show();
    optionsWin.focus();
    return;
  }
  optionsWin = new BrowserWindow({
    width: 520,
    height: 640,
    minWidth: 420,
    minHeight: 480,
    title: "Option - Danika x TeamPTS - Chatbox",
    icon: ICON,
    autoHideMenuBar: true,
    alwaysOnTop: !!store.settings.alwaysOnTopChat,
    backgroundColor: store.settings.darkMode ? "#1e1f22" : "#ffffff",
    webPreferences: { preload: path.join(__dirname, "preload.js"), contextIsolation: true, spellcheck: false },
  });
  optionsWin.setMenu(null);
  optionsWin.loadFile(path.join(__dirname, "renderer", "options.html"));
  optionsWin.webContents.on("before-input-event", (e, input) => {
    if (input.type === "keyDown" && input.key === "Escape") {
      e.preventDefault();
      optionsWin.close();
    }
  });
  if (chatWin && chatWin.isVisible()) {
    const b = chatWin.getBounds();
    const wa = screen.getDisplayMatching(b).workArea;
    const x = b.x - 530 >= wa.x ? b.x - 530 : Math.min(b.x + b.width + 10, wa.x + wa.width - 520);
    optionsWin.setPosition(Math.round(x), Math.max(wa.y, b.y));
  }
  optionsWin.on("closed", () => (optionsWin = null));
}

/** Bánh răng: bấm lần 1 mở bảng Option, bấm lần 2 đóng */
function toggleOptions() {
  if (optionsWin && !optionsWin.isDestroyed() && optionsWin.isVisible()) optionsWin.close();
  else openOptions();
}

const DEFAULT_QUICK_REPLIES = [
  {
    key: "/donehinh",
    text: "Dạ hình của anh chị đã về tới stu em rồi ạ, anh chị ghé em kiểm tra và nhận hình nhé ạ. Mình ghé em từ 11h - 21h ạ. Em cảm ơn mình nhiều",
  },
];

// ---------------- Tray ----------------
function buildTray() {
  const img = nativeImage.createFromPath(ICON);
  tray = new Tray(img.isEmpty() ? nativeImage.createEmpty() : img.resize({ width: 16, height: 16 }));
  tray.setToolTip("Danika x TeamPTS - Chatbox");
  tray.on("click", () => showChat());
  updateTrayMenu();
}

function updateTrayMenu() {
  const s = store.settings;
  tray.setContextMenu(
    Menu.buildFromTemplate([
      { label: "Mở cửa sổ chat", click: () => showChat() },
      { label: "Hiện lại bong bóng", click: () => resetBubble() },
      { label: "Mở Zalo PC", click: () => watcher.launch() },
      { type: "separator" },
      {
        label: "Mở app ⇄ mở Zalo PC",
        type: "checkbox",
        checked: s.syncLaunch,
        click: (i) => (store.setSettings({ syncLaunch: i.checked }), updateTrayMenu()),
      },
      {
        label: "Tắt Zalo PC ⇄ ẩn bong bóng / thoát app tắt Zalo PC",
        type: "checkbox",
        checked: s.syncClose,
        click: (i) => (store.setSettings({ syncClose: i.checked }), refreshBubbleVisibility(), updateTrayMenu()),
      },
      {
        label: IS_MAC ? "Khởi động cùng macOS" : "Khởi động cùng Windows",
        type: "checkbox",
        checked: s.autoStart !== false,
        click: (i) => (store.setSettings({ autoStart: i.checked }), applyLoginItem(), updateTrayMenu()),
      },
      {
        label: "Phím ` mở cửa sổ chat nhanh",
        type: "checkbox",
        checked: s.hotkeyBacktick !== false,
        click: (i) => (store.setSettings({ hotkeyBacktick: i.checked }), applyHotkey(), updateTrayMenu()),
      },
      {
        label: "Cửa sổ chat luôn nằm trên",
        type: "checkbox",
        checked: !!s.alwaysOnTopChat,
        click: (i) => {
          store.setSettings({ alwaysOnTopChat: i.checked });
          chatWin?.setAlwaysOnTop(i.checked);
          updateTrayMenu();
        },
      },
      { type: "separator" },
      { label: "Đăng xuất Zalo", click: () => zalo.logout() },
      { label: "Tắt bong bóng (giữ Zalo PC)", click: () => quitApp({ killZalo: false }) },
      { label: "Thoát cả Zalo PC", click: () => quitApp() },
    ])
  );
}

function loginItemOpts() {
  // khi chạy dev (electron .) cần truyền đường dẫn app; bản đóng gói thì không cần
  return app.isPackaged
    ? { path: process.execPath, args: ["--autostart"] }
    : { path: process.execPath, args: [app.getAppPath(), "--autostart"] };
}

function applyLoginItem() {
  const openAtLogin = store.settings.autoStart !== false;
  if (IS_MAC) {
    if (app.isPackaged) app.setLoginItemSettings({ openAtLogin });
    return;
  }
  // luôn ghi lại đường dẫn hiện tại (phòng khi thư mục Electron thay đổi)
  app.setLoginItemSettings({ ...loginItemOpts(), openAtLogin });
}

/** Trên macOS: tự tạo lối tắt (symlink) ra Desktop ở lần chạy bản cài đặt đầu tiên */
function ensureMacDesktopShortcut() {
  if (!IS_MAC || !app.isPackaged || store.settings._macDesktopShortcut) return;
  try {
    const fs = require("fs");
    const idx = process.execPath.indexOf(".app/");
    if (idx === -1) return;
    const bundlePath = process.execPath.slice(0, idx + 4);
    // bỏ qua nếu đang mở trực tiếp từ ổ đĩa ảo .dmg (/Volumes/...) chưa kéo vào Applications
    if (bundlePath.startsWith("/Volumes/")) return;
    const desktopDir = app.getPath("desktop");
    const linkPath = path.join(desktopDir, "Danika x TeamPTS - Chatbox.app");
    if (!fs.existsSync(linkPath)) {
      fs.symlinkSync(bundlePath, linkPath);
    }
    store.setSettings({ _macDesktopShortcut: true });
  } catch (e) {
    console.warn("[mac] tạo shortcut Desktop lỗi:", e?.message);
  }
}

async function quitApp({ killZalo = true } = {}) {
  if (quitting) return;
  quitting = true;
  zalo.stop();
  store.flush();
  watcher.stop();
  if (killZalo && store.settings.syncClose) await watcher.kill();
  app.quit();
}

// ---------------- IPC ----------------
function stripMsg(m) {
  const { raw, ...rest } = m;
  return { ...rest, canReact: !!raw?.cliMsgId };
}

function registerIpc() {
  ipcMain.handle("state:get", () => ({
    status: zalo.status,
    qr: zalo.qr,
    me: store.data.me,
    settings: store.settings,
    labels: zalo.labels,
    threads: zalo.listThreads(),
    unread: (() => {
      const t = unreadThreads();
      return { total: t.reduce((s, x) => s + x.unread, 0), top: t[0] || null, me: store.data.me };
    })(),
  }));
  ipcMain.handle("login:qr", () => zalo.loginQR());
  ipcMain.handle("login:retry", () => zalo.reconnectNow());
  ipcMain.handle("logout", () => zalo.logout());
  ipcMain.handle("threads:list", () => zalo.listThreads());
  ipcMain.handle("messages:get", async (_e, key) => (await zalo.getMessages(key)).map(stripMsg));
  ipcMain.handle("thread:open", (_e, key) => openThread(key));
  ipcMain.handle("tab:close", (_e, key) => closeTab(key));
  ipcMain.handle("send", async (_e, key, text) => stripMsg(await zalo.send(key, text)));
  ipcMain.handle("options:open", () => toggleOptions());
  ipcMain.handle("qr:list", () => store.settings.quickReplies || DEFAULT_QUICK_REPLIES);
  ipcMain.handle("qr:save", (_e, list) => {
    const clean = (list || [])
      .map((x) => ({ key: String(x.key || "").trim(), text: String(x.text || "") }))
      .filter((x) => x.key && x.text)
      .map((x) => ({ ...x, key: x.key.startsWith("/") ? x.key : "/" + x.key }));
    store.setSettings({ quickReplies: clean });
    send("settings:quickReplies", clean);
    return clean;
  });
  ipcMain.handle("theme:set", (_e, dark) => {
    store.setSettings({ darkMode: !!dark });
    // thanh tiêu đề cửa sổ (của Windows) đổi theo: tối/sáng
    nativeTheme.themeSource = dark ? "dark" : "light";
    send("settings:theme", !!dark);
    const bg = dark ? "#1e1f22" : "#ffffff";
    chatWin?.setBackgroundColor(bg);
    optionsWin?.setBackgroundColor(bg);
  });
  ipcMain.handle("react", (_e, key, msgId) => zalo.react(key, msgId));
  ipcMain.handle("users:get", (_e, uids) => zalo.getUsers(uids));
  ipcMain.handle("thread:pin", (_e, key) => zalo.togglePin(key));
  ipcMain.handle("stickers:detail", (_e, ids) => zalo.stickerDetails(ids));
  ipcMain.handle("stickers:search", (_e, kw) => zalo.searchStickers(kw));
  ipcMain.handle("stickers:recent", () => store.settings.recentStickers || []);
  ipcMain.handle("send:sticker", (_e, key, s) => zalo.sendSticker(key, s));
  ipcMain.handle("send:images", (_e, key, text, images) => zalo.sendImages(key, text, images));
  ipcMain.handle("open:url", (_e, url) => {
    if (/^https?:\/\//i.test(url)) shell.openExternal(url);
  });
  ipcMain.handle("settings:set", (_e, patch) => {
    store.setSettings(patch);
    if ("selectedLabels" in patch) broadcastUnread();
    if ("showOthers" in patch) {
      send("zalo:threads", zalo.listThreads());
      broadcastUnread();
    }
  });
  ipcMain.handle("zalo:openPc", (_e, key) => openInZaloPc(key));
  ipcMain.handle("chat:hide", () => hideChat());

  // bong bóng
  ipcMain.on("bubble:click", () => toggleChat());
  // nút X trên bong bóng: tắt hẳn bong bóng, KHÔNG tắt Zalo PC
  ipcMain.on("bubble:close", () => quitApp({ killZalo: false }));
  ipcMain.on("bubble:move", (_e, { x, y }) => {
    draggingBubble = true;
    clearTimeout(dragResetTimer);
    dragResetTimer = setTimeout(() => (draggingBubble = false), 3000);
    bubbleWin?.setPosition(Math.round(x), Math.round(y));
  });
  ipcMain.on("bubble:dragEnd", () => {
    draggingBubble = false;
    clearTimeout(dragResetTimer);
    snapBubble();
  });
  ipcMain.on("bubble:menu", () => {
    Menu.buildFromTemplate([
      { label: "Mở cửa sổ chat", click: () => showChat() },
      { label: "Mở Zalo PC", click: () => watcher.launch() },
      { type: "separator" },
      { label: "Tắt bong bóng (giữ Zalo PC)", click: () => quitApp({ killZalo: false }) },
      { label: "Thoát cả Zalo PC", click: () => quitApp() },
    ]).popup({ window: bubbleWin });
  });
}

// ---------------- Zalo events ----------------
function wireZalo() {
  zalo.on("state", (st) => {
    console.log("zalo state", st.status, st.message || "");
    send("zalo:state", { ...st, me: store.data.me });
    if (st.status === "logged_out" || st.status === "kicked") {
      // cần người dùng thao tác -> mở cửa sổ chat để hiện QR / thông báo
      if (!isAutostart || zaloPcRunning) showChat();
    }
  });
  zalo.on("message", ({ key, msg, thread, isOld }) => {
    if (zalo.isOther(key)) return; // tin trong mục "Khác" của Zalo: bỏ qua
    send("zalo:message", { key, msg: stripMsg(msg), thread });
    broadcastUnread();
    if (!isOld && !msg.isSelf && zalo.activeKey !== key && isAllowed(key)) {
      // chỉ báo trên bong bóng; cửa sổ chat chỉ mở khi bấm vào bong bóng
      bubbleWin?.webContents.send("bubble:ping", thread);
      const chatOpen = chatWin && chatWin.isVisible() && !chatWin.isMinimized();
      if (chatOpen) addTab(key);
      if (bubbleWin && !bubbleWin.isVisible() && Notification.isSupported()) {
        const n = new Notification({ title: thread.name, body: msg.text, silent: true });
        n.on("click", () => showChat(key));
        n.show();
      }
    }
  });
  zalo.on("thread", (t) => {
    if (zalo.isOther(t.key)) return;
    send("zalo:thread", t);
    broadcastUnread();
  });
  zalo.on("others", (keys) => {
    // đóng các tab thuộc mục "Khác" và cập nhật lại danh sách
    for (const k of keys) if (!store.settings.showOthers && store.settings.openTabs.includes(k)) closeTab(k);
    send("zalo:threads", zalo.listThreads());
    broadcastUnread();
  });
  zalo.on("pins", () => send("zalo:threads", zalo.listThreads()));
  zalo.on("users", (u) => send("zalo:users", u));
  zalo.on("reaction", (r) => send("zalo:reaction", r));
  zalo.on("labels", (labels) => {
    send("zalo:labels", labels);
    broadcastUnread();
  });
}

// ---------------- Boot ----------------
app.whenReady().then(() => {
  if (IS_MAC && app.isPackaged && app.getLoginItemSettings().wasOpenedAtLogin) {
    isAutostart = true;
  }
  store = new Store();
  nativeTheme.themeSource = store.settings.darkMode ? "dark" : "light";
  zalo = new ZaloService(store);
  watcher = new ZaloPcWatcher();

  registerIpc();
  wireZalo();
  createBubble();
  createChat();
  buildTray();

  applyLoginItem();
  ensureMacDesktopShortcut();
  applyHotkey();

  watcher.on("started", () => {
    zaloPcRunning = true;
    if (store.settings.syncLaunch || store.settings.syncClose) refreshBubbleVisibility();
  });
  watcher.on("stopped", ({ initial }) => {
    zaloPcRunning = false;
    if (initial && !isAutostart && store.settings.syncLaunch) {
      // người dùng tự mở app -> mở luôn Zalo PC
      if (watcher.launch()) return;
      console.warn("Không tìm thấy Zalo.exe để tự mở");
    }
    refreshBubbleVisibility();
  });
  watcher.start();

  bubbleWin.webContents.once("did-finish-load", () => {
    refreshBubbleVisibility();
    broadcastUnread();
  });

  // Watchdog định kỳ 4s + sự kiện màn hình & thức dậy từ chế độ ngủ/khoá máy
  setInterval(() => ensureBubbleAlive(), 4000);
  screen.on("display-added", () => ensureBubbleAlive());
  screen.on("display-removed", () => ensureBubbleAlive());
  screen.on("display-metrics-changed", () => ensureBubbleAlive());
  const onWake = () => {
    ensureBubbleAlive({ reload: true });
    if (zalo && !["connected", "connecting", "logged_out", "qr", "qr_loading", "scanned"].includes(zalo.status)) {
      zalo.reconnectNow();
    }
  };
  powerMonitor.on("resume", onWake);
  powerMonitor.on("unlock-screen", onWake);

  zalo.start();
});

app.on("second-instance", (_e, argv = []) => {
  if (argv.includes("--options")) return openOptions(); // mở thẳng bảng Option từ dòng lệnh
  // mở lại app khi đang chạy: khôi phục bong bóng (phòng khi nó bị mất hiển thị) rồi hiện cửa sổ chat
  if (bubbleWin && !bubbleWin.isDestroyed()) {
    ensureBubbleAlive({ reload: true });
  } else resetBubble();
  showChat();
});
app.on("activate", () => showChat());
app.on("window-all-closed", (e) => e.preventDefault());
app.on("will-quit", () => globalShortcut.unregisterAll());
// GPU bị crash làm cửa sổ trong suốt (bong bóng) không vẽ được nữa -> tải lại bong bóng
app.on("child-process-gone", (_e, d) => {
  console.error("child process gone", d.type, d.reason);
  if (d.type === "GPU" && !quitting && bubbleWin && !bubbleWin.isDestroyed()) {
    setTimeout(() => bubbleWin?.reload(), 1000);
  }
});
app.on("before-quit", () => {
  quitting = true;
  store?.flush();
});
