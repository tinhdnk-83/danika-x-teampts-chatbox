// Kết nối Zalo bằng zca-js: đăng nhập QR / phiên đã lưu, nghe tin realtime, gửi tin, nhãn phân loại
const { EventEmitter } = require("events");

const ThreadType = { User: 0, Group: 1 };
const LoginEvt = { Generated: 0, Expired: 1, Scanned: 2, Declined: 3, GotInfo: 4 };
const CloseReason = { Duplicate: 3000, Kick: 3003 };
const HEART = "/-heart"; // Reactions.HEART trong zca-js

function threadKey(isGroup, id) {
  return isGroup ? "g" + id : String(id);
}

function describeContent(msgType, content) {
  if (typeof content === "string") return { text: content };
  const c = content || {};
  switch (msgType) {
    case "chat.photo":
      // ưu tiên ảnh gốc (href/hd) để hiển thị đúng tỉ lệ, nét
      return { text: "[Hình ảnh]", image: c.href || c.hdUrl || c.thumb || "", thumb: c.thumb || "" };
    case "chat.sticker":
      return {
        text: "[Sticker]",
        sticker: c.id ? { id: Number(c.id), cateId: Number(c.catId ?? c.cateId ?? 0), type: Number(c.type ?? 0) } : null,
      };
    case "chat.gif":
      return { text: "[GIF]", image: c.thumb || c.href || "" };
    case "chat.voice":
      return { text: "[Tin nhắn thoại]" };
    case "chat.video.msg":
      return { text: "[Video]", image: c.thumb || "" };
    case "share.file":
      return { text: "[Tệp] " + (c.title || "") };
    case "chat.recommended":
    case "chat.link": {
      const href = c.href || "";
      let domain = "";
      try {
        domain = new URL(href).hostname.replace(/^www\./, "");
      } catch {}
      return {
        text: href || c.title || "[Liên kết]",
        link: href ? { href, title: c.title || "", desc: c.description || "", thumb: c.thumb || "", domain } : null,
      };
    }
    default:
      return { text: c.title || c.description || c.msg || `[${msgType || "Tin nhắn"}]` };
  }
}

function convertMessage(m) {
  const d = m.data;
  const isGroup = m.type === ThreadType.Group;
  const { text, image, thumb, sticker, link } = describeContent(d.msgType, d.content);
  return {
    key: threadKey(isGroup, m.threadId),
    isGroup,
    msg: {
      msgId: String(d.msgId),
      ts: Number(d.ts) || Date.now(),
      isSelf: !!m.isSelf,
      from: String(d.uidFrom),
      fromName: d.dName || "",
      text,
      image: image || "",
      thumb: thumb || "",
      sticker: sticker || null,
      link: link || null,
      raw: {
        msgId: String(d.msgId),
        cliMsgId: String(d.cliMsgId),
        uidFrom: String(d.uidFrom),
        idTo: String(d.idTo),
        msgType: d.msgType,
        st: d.st,
        at: d.at,
        cmd: d.cmd,
        ts: d.ts,
      },
    },
  };
}

class ZaloService extends EventEmitter {
  constructor(store) {
    super();
    this.store = store;
    this.api = null;
    this.zca = null;
    this.status = "idle";
    this.qr = null;
    this.labels = [];
    this.activeKey = null; // hội thoại đang mở & cửa sổ chat đang hiện
    this._pendingUsers = new Set();
    this._pendingGroups = new Set();
    this._profileTimer = null;
    this._gen = 0; // thế hệ kết nối hiện tại (chặn listener cũ chạy chồng nhau)
    this._starting = null;
    this._reconnectTimer = null;
    this._retryAttempt = 0;
    this._lastDupAt = 0;
  }

  setStatus(status, extra = {}) {
    this.status = status;
    this.emit("state", { status, ...extra });
  }

  async lib() {
    if (!this.zca) this.zca = await import("zca-js");
    return this.zca;
  }

  newClient(Zalo) {
    return new Zalo({ selfListen: true, checkUpdate: false, logging: false });
  }

  /** Dọn sạch hoàn toàn phiên WebSocket & timer cũ trước khi tạo kết nối mới */
  _teardownApi() {
    clearTimeout(this._reconnectTimer);
    this._reconnectTimer = null;
    clearInterval(this._onlineTimer);
    clearInterval(this._labelTimer);
    const old = this.api;
    this.api = null;
    if (old?.listener) {
      try {
        old.listener.canRetry = () => false;
        old.listener.removeAllListeners();
        old.listener.stop();
      } catch {}
    }
  }

  _isTransientNetworkError(e) {
    const msg = String(e?.message || e || "").toLowerCase();
    const code = String(e?.code || "").toUpperCase();
    if (["ENOTFOUND", "ETIMEDOUT", "ECONNRESET", "ECONNREFUSED", "EAI_AGAIN", "ENETUNREACH", "UND_ERR_CONNECT_TIMEOUT"].includes(code)) {
      return true;
    }
    return /timeout|timed out|network|fetch failed|socket hang up|econnreset|enotfound|eai_again|502|503|504/.test(msg);
  }

  _scheduleReconnect(reasonMsg = "Đang tự kết nối lại Zalo...", customDelayMs = null) {
    clearTimeout(this._reconnectTimer);
    const delays = [1500, 3000, 6000, 12000, 20000];
    const delay = customDelayMs ?? delays[Math.min(this._retryAttempt, delays.length - 1)];
    this._retryAttempt++;
    this.setStatus("reconnecting", { message: reasonMsg });
    console.log(`[zalo] tự kết nối lại sau ${delay}ms (lần ${this._retryAttempt}): ${reasonMsg}`);
    this._reconnectTimer = setTimeout(() => {
      this._reconnectTimer = null;
      this.start();
    }, delay);
  }

  /** Bấm "Kết nối lại" thủ công hoặc khi máy tính vừa thức dậy từ chế độ ngủ */
  reconnectNow() {
    this._retryAttempt = 0;
    this._lastDupAt = 0;
    clearTimeout(this._reconnectTimer);
    this._reconnectTimer = null;
    return this.start();
  }

  /** Khởi động: thử đăng nhập lại bằng phiên đã lưu, nếu không có thì chờ quét QR */
  async start() {
    if (this._starting) return this._starting;
    this._starting = this._doStart().finally(() => {
      this._starting = null;
    });
    return this._starting;
  }

  async _doStart() {
    const cred = this.store.loadCredentials();
    if (!cred) {
      this._teardownApi();
      return this.setStatus("logged_out");
    }
    const gen = ++this._gen;
    this._teardownApi();
    this.setStatus(this._retryAttempt > 0 ? "reconnecting" : "connecting");
    try {
      const { Zalo } = await this.lib();
      const api = await this.newClient(Zalo).login(cred);
      if (gen !== this._gen) {
        try {
          api?.listener?.stop();
        } catch {}
        return;
      }
      await this.onLoggedIn(api, gen);
    } catch (e) {
      if (gen !== this._gen) return;
      console.error("[zalo] login bằng phiên cũ lỗi:", e?.message || e);
      if (this._isTransientNetworkError(e)) {
        return this._scheduleReconnect("Mất kết nối mạng tạm thời, đang thử kết nối lại...");
      }
      this.setStatus("logged_out", { message: "Phiên đăng nhập đã hết hạn, vui lòng quét QR lại." });
    }
  }

  async loginQR() {
    const gen = ++this._gen;
    this._retryAttempt = 0;
    this._lastDupAt = 0;
    this._teardownApi();
    const { Zalo } = await this.lib();
    this.setStatus("qr_loading");
    try {
      const api = await this.newClient(Zalo).loginQR({}, (evt) => {
        if (gen !== this._gen) return;
        switch (evt.type) {
          case LoginEvt.Generated:
            this.qr = "data:image/png;base64," + evt.data.image;
            this.setStatus("qr", { qr: this.qr });
            break;
          case LoginEvt.Expired:
            this.setStatus("qr_loading", { message: "Mã QR hết hạn, đang tạo mã mới..." });
            evt.actions.retry();
            break;
          case LoginEvt.Scanned:
            this.setStatus("scanned", { name: evt.data.display_name, avatar: evt.data.avatar });
            break;
          case LoginEvt.Declined:
            this.setStatus("logged_out", { message: "Bạn đã từ chối đăng nhập trên điện thoại." });
            break;
          case LoginEvt.GotInfo:
            this.store.saveCredentials({
              cookie: evt.data.cookie,
              imei: evt.data.imei,
              userAgent: evt.data.userAgent,
            });
            break;
        }
      });
      if (gen !== this._gen) return;
      if (api) await this.onLoggedIn(api, gen);
    } catch (e) {
      if (gen !== this._gen) return;
      console.error("[zalo] loginQR lỗi:", e);
      this.setStatus("logged_out", { message: "Đăng nhập thất bại: " + (e?.message || e) });
    }
  }

  async onLoggedIn(api, gen = this._gen) {
    if (gen !== this._gen) return;
    this.api = api;
    this.setStatus("connecting");
    try {
      const info = await api.fetchAccountInfo();
      if (gen !== this._gen) return;
      const p = info?.profile || info;
      this.store.data.me = {
        id: String(p.userId || api.getOwnId()),
        name: p.displayName || p.zaloName || "",
        avatar: p.avatar || "",
      };
      this.store.save();
    } catch (e) {
      console.warn("[zalo] fetchAccountInfo:", e?.message);
    }
    if (gen !== this._gen) return;

    const l = api.listener;
    l.on("connected", () => {
      if (gen !== this._gen) return;
      this._retryAttempt = 0;
      this.setStatus("connected");
      clearInterval(this._onlineTimer);
      this._onlineTimer = setInterval(() => this.touchOnline(), 60 * 1000);
      // lần đầu đăng nhập: không đánh dấu tin cũ là chưa đọc
      if (!this.store.data.lastOnline) this.touchOnline();
    });
    l.once("cipher_key", () => {
      if (gen !== this._gen) return;
      // lấy lại tin đến trong lúc app tắt / mất kết nối (gọi sau khi đã nhận khoá giải mã cipher_key)
      try {
        l.requestOldMessages(ThreadType.User);
        l.requestOldMessages(ThreadType.Group);
      } catch (e) {
        console.warn("[zalo] requestOldMessages:", e?.message);
      }
    });
    l.on("message", (m) => gen === this._gen && this.handleMessage(m, false));
    l.on("reaction", (r) => gen === this._gen && this.handleReaction(r));
    l.on("old_messages", (msgs) => {
      if (gen !== this._gen) return;
      for (const m of msgs || []) this.handleMessage(m, true);
    });
    l.on("closed", (code, reason) => {
      if (gen !== this._gen) return;
      console.log("[zalo] ws closed:", code, reason || "");
      this._teardownApi();
      if (code === CloseReason.Kick) {
        this.setStatus("kicked", {
          message: "Phiên bị ngắt từ thiết bị khác (3003). Bấm Kết nối lại để tiếp tục.",
        });
        return;
      }
      if (code === CloseReason.Duplicate) {
        const now = Date.now();
        if (now - this._lastDupAt < 45 * 1000) {
          this.setStatus("kicked", {
            message: "Tài khoản đang mở Zalo Web ở nơi khác (3000). Hãy đóng tab Zalo Web đó rồi bấm Kết nối lại.",
          });
          return;
        }
        this._lastDupAt = now;
        this._scheduleReconnect("Đang đồng bộ lại kết nối Zalo...", 3500);
        return;
      }
      // NORMAL_CLOSURE (1000), AbnormalClosure (1006) hoặc máy chủ Zalo xoay vòng kết nối sau vài giờ -> tự đăng nhập & mở lại socket mới
      this._scheduleReconnect("Đang tự động làm mới kết nối Zalo...");
    });
    l.on("disconnected", (code, reason) => {
      if (gen !== this._gen) return;
      console.log("[zalo] ws disconnected:", code, reason || "");
    });
    l.on("error", (e) => console.warn("[zalo] listener error", e?.message || e));
    // Tắt retry ngầm của zca-js để tránh 2 listener cũ-mới tự đá nhau (mã 3000 -> NORMAL_CLOSURE); ZaloService tự quản lý kết nối lại sạch sẽ
    l.start({ retryOnClose: false });

    this.refreshLabels();
    this.refreshOthers();
    this.refreshPins();
    clearInterval(this._labelTimer);
    this._labelTimer = setInterval(() => {
      this.refreshLabels();
      this.refreshOthers();
      this.refreshPins();
    }, 5 * 60 * 1000);

    // bổ sung tên/avatar cho các hội thoại thiếu
    for (const t of Object.values(this.store.data.threads)) {
      if (!t.name || !t.avatar) this.queueProfile(t);
    }
  }

  handleMessage(m, isOld) {
    let c;
    try {
      c = convertMessage(m);
    } catch (e) {
      return console.warn("[zalo] convert lỗi", e);
    }
    const isNew = this.store.addMessage(c.key, c.isGroup, c.msg);
    if (!isNew) return;
    const t = this.store.data.threads[c.key];
    if (!c.msg.isSelf && !isOld && this.activeKey !== c.key) t.unread += 1;
    const lastOnline = this.store.data.lastOnline || 0;
    if (!c.msg.isSelf && isOld && lastOnline && c.msg.ts > lastOnline) {
      // tin đến trong lúc app tắt: tính là chưa đọc
      if (c.msg.ts > (t.readTs || 0) && this.activeKey !== c.key) t.unread += 1;
    }
    if (!c.msg.isSelf && this.activeKey === c.key) this.markRead(c.key);
    if (!t.name || !t.avatar || (t.isGroup && !t.memberCount)) this.queueProfile(t);
    if (c.isGroup && !c.msg.isSelf && !this.users()[c.msg.from]) this.queueUser(c.msg.from);
    this.emit("message", { key: c.key, msg: c.msg, thread: this.summary(t), isOld });
  }

  queueProfile(t) {
    (t.isGroup ? this._pendingGroups : this._pendingUsers).add(t.id);
    this._scheduleFlush();
  }

  /** Lấy tên/avatar của một người (người gửi trong nhóm, thành viên nhóm) */
  queueUser(uid) {
    if (!uid) return;
    (this._pendingSenders = this._pendingSenders || new Set()).add(String(uid));
    this._scheduleFlush();
  }

  users() {
    return (this.store.data.users = this.store.data.users || {});
  }

  /** Trả về thông tin đã biết; ai chưa có thì xếp hàng tải (kết quả báo về qua sự kiện "users") */
  getUsers(uids) {
    const cache = this.users();
    const out = {};
    for (const u of uids || []) {
      if (cache[u]) out[u] = cache[u];
      else this.queueUser(u);
    }
    return out;
  }

  _scheduleFlush() {
    clearTimeout(this._profileTimer);
    this._profileTimer = setTimeout(() => this.flushProfiles(), 600);
  }

  async flushProfiles() {
    if (!this.api) return;
    const senders = [...(this._pendingSenders || [])];
    const users = [...new Set([...this._pendingUsers, ...senders])];
    const groups = [...this._pendingGroups];
    this._pendingUsers.clear();
    this._pendingGroups.clear();
    this._pendingSenders?.clear();
    const threads = this.store.data.threads;
    const cache = this.users();
    const updated = {};
    for (let i = 0; i < users.length; i += 50) {
      try {
        const res = await this.api.getUserInfo(users.slice(i, i + 50));
        for (const [k, p] of Object.entries(res?.changed_profiles || {})) {
          const uid = k.replace(/_\d+$/, "");
          const info = { name: p.displayName || p.zaloName || "", avatar: p.avatar || "" };
          cache[uid] = info;
          updated[uid] = info;
          const t = threads[uid];
          if (!t) continue;
          t.name = info.name || t.name;
          t.avatar = info.avatar || t.avatar;
          this.emit("thread", this.summary(t));
        }
      } catch (e) {
        console.warn("[zalo] getUserInfo:", e?.message);
      }
    }
    for (let i = 0; i < groups.length; i += 20) {
      try {
        const res = await this.api.getGroupInfo(groups.slice(i, i + 20));
        for (const [gid, g] of Object.entries(res?.gridInfoMap || {})) {
          const t = threads["g" + gid];
          if (!t) continue;
          t.name = g.name || t.name;
          t.avatar = g.avt || g.fullAvt || t.avatar;
          // thành viên: số lượng + 4 người đầu để ghép avatar nhóm
          const mems = (g.currentMems || []).filter((m) => m?.id);
          for (const m of mems) cache[m.id] = { name: m.dName || m.zaloName || "", avatar: m.avatar || "" };
          const ids = mems.length ? mems.map((m) => String(m.id)) : (g.memVerList || []).map((s) => String(s).split("_")[0]);
          t.memberCount = g.totalMember || ids.length || t.memberCount || 0;
          t.memberIds = ids.slice(0, 4);
          for (const id of t.memberIds) if (!cache[id]) this.queueUser(id);
          this.emit("thread", this.summary(t));
        }
      } catch (e) {
        console.warn("[zalo] getGroupInfo:", e?.message);
      }
    }
    if (Object.keys(updated).length) {
      this.emit("users", updated);
      // cập nhật avatar ghép của các nhóm có thành viên vừa tải
      for (const t of Object.values(threads)) {
        if (t.isGroup && t.memberIds?.some((id) => updated[id])) this.emit("thread", this.summary(t));
      }
    }
    this.store.save();
  }

  /** Hội thoại nằm trong mục "Khác" của Zalo (archived chat) -> ẩn khỏi bong bóng & chat nhanh */
  async refreshOthers() {
    if (!this.api) return;
    try {
      const res = await this.api.getArchivedChatList();
      const items = res?.items || [];
      console.log("[zalo] mục Khác:", items.length, "hội thoại. Mẫu:", JSON.stringify(items.slice(0, 3)));
      const set = new Set();
      for (const it of items) {
        if (typeof it === "string" || typeof it === "number") {
          set.add(String(it));
          continue;
        }
        const id = String(it.id ?? it.threadId ?? it.convId ?? it.userId ?? it.groupId ?? "");
        if (!id) continue;
        const isGroup = it.type === ThreadType.Group || it.type === "group" || it.isGroup || id.startsWith("g");
        set.add(isGroup && !id.startsWith("g") ? "g" + id : id);
      }
      this.otherKeys = set;
      this.emit("others", [...set]);
    } catch (e) {
      console.warn("[zalo] getArchivedChatList:", e?.message);
    }
  }

  isOther(key) {
    // bật thẻ "Khác" -> hiện cả hội thoại mục Khác
    if (this.store.settings.showOthers) return false;
    return !!this.otherKeys?.has(key);
  }

  // ---------- Ghim hội thoại (đồng bộ với ghim của Zalo) ----------
  async refreshPins() {
    if (!this.api) return;
    try {
      const res = await this.api.getPinConversations();
      const set = new Set();
      for (const c of res?.conversations || []) {
        const s = String(c);
        set.add(s.startsWith("u") ? s.slice(1) : s); // "u123" -> "123", "g456" giữ nguyên
      }
      this.pinned = set;
      this.emit("pins");
    } catch (e) {
      console.warn("[zalo] getPinConversations:", e?.message);
    }
  }

  async togglePin(key) {
    const t = this.store.data.threads[key];
    if (!t) throw new Error("Không tìm thấy hội thoại");
    this.pinned = this.pinned || new Set();
    const pin = !this.pinned.has(key);
    if (this.api) {
      await this.api.setPinnedConversations(pin, [t.id], t.isGroup ? ThreadType.Group : ThreadType.User);
    }
    pin ? this.pinned.add(key) : this.pinned.delete(key);
    this.emit("pins");
    return pin;
  }

  async refreshLabels() {
    if (!this.api) return;
    try {
      const res = await this.api.getLabels();
      this.labels = (res?.labelData || []).map((l) => ({
        id: l.id,
        text: l.text,
        color: l.color,
        emoji: l.emoji,
        conversations: (l.conversations || []).map(String),
      }));
      // tạo sẵn hội thoại cho các cuộc trò chuyện có nhãn (để lọc được kể cả khi chưa có tin mới)
      for (const l of this.labels) {
        for (const key of l.conversations) {
          const isGroup = key.startsWith("g");
          const t = this.store.ensureThread(key, isGroup);
          if (!t.name || !t.avatar) this.queueProfile(t);
        }
      }
      this.emit("labels", this.labels);
    } catch (e) {
      console.warn("[zalo] getLabels:", e?.message);
    }
  }

  summary(t) {
    const cache = this.users();
    return {
      key: t.key,
      id: t.id,
      isGroup: t.isGroup,
      name: t.name || (t.isGroup ? "Nhóm " : "") + t.id,
      avatar: t.avatar,
      memberCount: t.memberCount || 0,
      memberAvatars: (t.memberIds || []).map((id) => cache[id]?.avatar).filter(Boolean),
      pinned: !!this.pinned?.has(t.key),
      lastTs: t.lastTs,
      lastText: t.lastText,
      unread: t.unread,
    };
  }

  listThreads() {
    return Object.values(this.store.data.threads)
      .filter((t) => !this.isOther(t.key))
      .map((t) => this.summary(t))
      .sort((a, b) => b.pinned - a.pinned || b.lastTs - a.lastTs);
  }

  totalUnread() {
    return Object.values(this.store.data.threads).reduce((s, t) => s + (t.unread || 0), 0);
  }

  async getMessages(key) {
    const t = this.store.data.threads[key];
    if (!t) return [];
    if (t.isGroup && !t.memberCount) this.queueProfile(t);
    this._historyLoaded = this._historyLoaded || new Set();
    if (t.isGroup && this.api && t.messages.length < 20 && !this._historyLoaded.has(key)) {
      this._historyLoaded.add(key);
      try {
        const res = await this.api.getGroupChatHistory(t.id, 50);
        for (const gm of res?.groupMsgs || []) {
          const c = convertMessage(gm);
          this.store.addMessage(c.key, true, c.msg);
        }
      } catch (e) {
        if (!String(e?.message || "").includes("404")) {
          console.warn("[zalo] getGroupChatHistory:", e?.message);
        }
      }
    }
    return t.messages;
  }

  markRead(key) {
    const t = this.store.data.threads[key];
    if (!t) return;
    const had = t.unread;
    t.unread = 0;
    t.readTs = Date.now();
    this.store.save();
    if (had) this.emit("thread", this.summary(t));
    const lastIn = [...t.messages].reverse().find((m) => !m.isSelf && m.raw);
    if (this.api && lastIn && had) {
      this.api
        .sendSeenEvent(lastIn.raw, t.isGroup ? ThreadType.Group : ThreadType.User)
        .catch((e) => console.warn("[zalo] sendSeenEvent:", e?.message));
    }
  }

  // ---------- Sticker ----------
  async stickerDetails(ids) {
    const cache = (this.store.data.stickers = this.store.data.stickers || {});
    if (!this.api) return ids.map((id) => cache[Number(id)]).filter(Boolean);
    const need = [...new Set(ids.map(Number))].filter((id) => !cache[id]);
    for (let i = 0; i < need.length; i += 20) {
      try {
        const res = await this.api.getStickersDetail(need.slice(i, i + 20));
        for (const s of res || []) {
          cache[s.id] = { id: s.id, cateId: s.cateId, type: s.type, url: s.stickerWebpUrl || s.stickerUrl || "", text: s.text || "" };
        }
      } catch (e) {
        console.warn("[zalo] getStickersDetail:", e?.message);
      }
    }
    this.store.save();
    return ids.map((id) => cache[Number(id)]).filter(Boolean);
  }

  async searchStickers(keyword) {
    if (!this.api || !keyword) return [];
    try {
      const ids = (await this.api.getStickers(keyword)) || [];
      return this.stickerDetails(ids.slice(0, 48));
    } catch (e) {
      console.warn("[zalo] getStickers:", e?.message);
      return [];
    }
  }

  async sendSticker(key, s) {
    if (!this.api) throw new Error("Chưa đăng nhập Zalo");
    const t = this.store.data.threads[key];
    if (!t) throw new Error("Không tìm thấy hội thoại");
    await this.api.sendSticker({ id: Number(s.id), cateId: Number(s.cateId), type: Number(s.type) }, t.id, t.isGroup ? ThreadType.Group : ThreadType.User);
    // lưu "gần đây"
    const rec = (this.store.settings.recentStickers || []).filter((x) => x.id !== s.id);
    rec.unshift(s);
    this.store.setSettings({ recentStickers: rec.slice(0, 24) });
    // tin sticker sẽ về qua listener (selfListen) nên không thêm thủ công
  }

  /** Gửi ảnh (dán từ clipboard) kèm chữ */
  async sendImages(key, text, images) {
    if (!this.api) throw new Error("Chưa đăng nhập Zalo");
    const t = this.store.data.threads[key];
    if (!t) throw new Error("Không tìm thấy hội thoại");
    const attachments = images.map((im, i) => {
      const data = Buffer.from(im.base64, "base64");
      const ext = (im.mime || "image/png").split("/")[1].replace("jpeg", "jpg");
      return {
        data,
        filename: `paste_${Date.now()}_${i}.${ext}`,
        metadata: { totalSize: data.length, width: im.width, height: im.height },
      };
    });
    await this.api.sendMessage({ msg: text || "", attachments }, t.id, t.isGroup ? ThreadType.Group : ThreadType.User);
    // ảnh/chữ sẽ về qua listener (selfListen) kèm link ảnh thật trên server Zalo
  }

  async send(key, text) {
    if (!this.api) throw new Error("Chưa đăng nhập Zalo");
    const t = this.store.data.threads[key];
    if (!t) throw new Error("Không tìm thấy hội thoại");
    const res = await this.api.sendMessage(
      { msg: text },
      t.id,
      t.isGroup ? ThreadType.Group : ThreadType.User
    );
    const msgId = String(res?.message?.msgId ?? "local-" + Date.now());
    const msg = { msgId, ts: Date.now(), isSelf: true, from: this.store.data.me?.id || "", fromName: "", text, image: "" };
    if (this.store.addMessage(key, t.isGroup, msg)) {
      this.emit("message", { key, msg, thread: this.summary(t), isOld: false });
    }
    return msg;
  }

  async logout() {
    this._gen++;
    this._retryAttempt = 0;
    this._teardownApi();
    this.store.clearCredentials();
    this.setStatus("logged_out");
  }

  /** Ai đó (kể cả mình, từ Zalo PC/điện thoại) thả cảm xúc -> cập nhật tim trên tin nhắn */
  handleReaction(r) {
    try {
      const d = r.data;
      const key = threadKey(r.isGroup, r.threadId);
      const t = this.store.data.threads[key];
      if (!t) return;
      const from = r.isSelf ? this.store.data.me?.id || "me" : String(d.uidFrom);
      for (const rm of d.content?.rMsg || []) {
        const m = t.messages.find((x) => x.msgId === String(rm.gMsgID));
        if (!m) continue;
        const set = new Set(m.reactors || []);
        if (d.content.rIcon === HEART) set.add(from);
        else if (!d.content.rIcon) set.delete(from); // bỏ cảm xúc
        else continue; // cảm xúc khác: không hiển thị
        m.reactors = [...set];
        this.store.save();
        this.emit("reaction", { key, msgId: m.msgId, reactors: m.reactors });
      }
    } catch (e) {
      console.warn("[zalo] reaction lỗi", e?.message);
    }
  }

  /** Thả tim cho một tin nhắn (đồng bộ sang Zalo PC/điện thoại qua server Zalo) */
  async react(key, msgId) {
    if (!this.api) throw new Error("Chưa đăng nhập Zalo");
    const t = this.store.data.threads[key];
    const m = t?.messages.find((x) => x.msgId === msgId);
    if (!m) throw new Error("Không tìm thấy tin nhắn");
    if (!m.raw?.cliMsgId) throw new Error("Tin này chưa đủ thông tin để thả tim, thử lại sau vài giây");
    await this.api.addReaction(HEART, {
      data: { msgId: m.msgId, cliMsgId: String(m.raw.cliMsgId) },
      threadId: t.id,
      type: t.isGroup ? ThreadType.Group : ThreadType.User,
    });
    const me = this.store.data.me?.id || "me";
    m.reactors = [...new Set([...(m.reactors || []), me])];
    this.store.save();
    this.emit("reaction", { key, msgId, reactors: m.reactors });
    return m.reactors;
  }

  touchOnline() {
    this.store.data.lastOnline = Date.now();
    this.store.save();
  }

  stop() {
    if (this.status === "connected") this.touchOnline();
    this._gen++;
    this._teardownApi();
  }
}

module.exports = { ZaloService };
