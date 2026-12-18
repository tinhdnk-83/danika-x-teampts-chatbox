// Lưu dữ liệu cục bộ: tin nhắn, hội thoại, cài đặt (JSON) + phiên đăng nhập (mã hoá bằng safeStorage)
const fs = require("fs");
const path = require("path");
const { app, safeStorage } = require("electron");

const MAX_MSG_PER_THREAD = 500;

class Store {
  constructor() {
    this.dir = app.getPath("userData");
    this.dataFile = path.join(this.dir, "data.json");
    this.credFile = path.join(this.dir, "session.bin");
    this.data = {
      threads: {}, // key -> { key, id, isGroup, name, avatar, lastTs, lastText, unread, messages: [] }
      settings: {
        bubblePos: null,
        openTabs: [],
        activeTab: null,
        selectedLabels: [],
        syncLaunch: true, // mở app -> mở Zalo PC, mở Zalo PC -> hiện bong bóng
        syncClose: true, // tắt Zalo PC -> ẩn bong bóng; thoát app -> tắt Zalo PC
        alwaysOnTopChat: true,
      },
      me: null,
    };
    this._timer = null;
    this.load();
  }

  load() {
    try {
      const raw = JSON.parse(fs.readFileSync(this.dataFile, "utf8"));
      this.data.threads = raw.threads || {};
      this.data.settings = { ...this.data.settings, ...(raw.settings || {}) };
      this.data.me = raw.me || null;
      this.data.lastOnline = raw.lastOnline || 0;
      this.data.stickers = raw.stickers || {};
      this.data.users = raw.users || {};
    } catch {
      /* lần đầu chạy */
    }
  }

  save() {
    clearTimeout(this._timer);
    this._timer = setTimeout(() => this.flush(), 800);
  }

  flush() {
    clearTimeout(this._timer);
    try {
      fs.mkdirSync(this.dir, { recursive: true });
      const tmp = this.dataFile + ".tmp";
      fs.writeFileSync(tmp, JSON.stringify(this.data));
      fs.renameSync(tmp, this.dataFile);
    } catch (e) {
      console.error("[store] save error", e);
    }
  }

  get settings() {
    return this.data.settings;
  }

  setSettings(patch) {
    Object.assign(this.data.settings, patch);
    this.save();
  }

  // ---------- Hội thoại ----------
  ensureThread(key, isGroup) {
    let t = this.data.threads[key];
    if (!t) {
      t = this.data.threads[key] = {
        key,
        id: isGroup ? key.slice(1) : key,
        isGroup,
        name: "",
        avatar: "",
        lastTs: 0,
        lastText: "",
        unread: 0,
        messages: [],
      };
    }
    return t;
  }

  /** Thêm tin, trả về true nếu là tin mới (chưa có) */
  addMessage(key, isGroup, msg) {
    const t = this.ensureThread(key, isGroup);
    const existing = t.messages.find((m) => m.msgId === msg.msgId);
    if (existing) {
      // tin mình gửi từ app: bản "echo" từ server có thêm raw (cliMsgId) -> bổ sung để thả tim được
      if (msg.raw && !existing.raw) {
        existing.raw = msg.raw;
        this.save();
      }
      return false;
    }
    t.messages.push(msg);
    if (t.messages.length > 1 && msg.ts < t.messages[t.messages.length - 2].ts) {
      t.messages.sort((a, b) => a.ts - b.ts);
    }
    if (t.messages.length > MAX_MSG_PER_THREAD) {
      t.messages.splice(0, t.messages.length - MAX_MSG_PER_THREAD);
    }
    if (msg.ts >= t.lastTs) {
      t.lastTs = msg.ts;
      t.lastText = (msg.isSelf ? "Bạn: " : "") + msg.text;
    }
    this.save();
    return true;
  }

  // ---------- Phiên đăng nhập ----------
  saveCredentials(cred) {
    const json = JSON.stringify(cred);
    const buf = safeStorage.isEncryptionAvailable()
      ? safeStorage.encryptString(json)
      : Buffer.from(json, "utf8");
    fs.mkdirSync(this.dir, { recursive: true });
    fs.writeFileSync(this.credFile, buf);
  }

  loadCredentials() {
    try {
      const buf = fs.readFileSync(this.credFile);
      const json = safeStorage.isEncryptionAvailable()
        ? safeStorage.decryptString(buf)
        : buf.toString("utf8");
      return JSON.parse(json);
    } catch {
      return null;
    }
  }

  clearCredentials() {
    try {
      fs.unlinkSync(this.credFile);
    } catch {}
  }
}

module.exports = { Store };
