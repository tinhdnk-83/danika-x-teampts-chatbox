const $ = (id) => document.getElementById(id);
const S = {
  status: "idle",
  me: null,
  settings: { openTabs: [], activeTab: null, selectedLabels: [] },
  labels: [],
  threads: new Map(),
  messages: [],
  listMode: false,
};

// ---------- helpers ----------
function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}
function setAva(node, url, name) {
  if (url) {
    node.style.backgroundImage = `url(${JSON.stringify(url)})`;
    node.textContent = "";
  } else {
    node.style.backgroundImage = "";
    node.textContent = (name || "?").trim().charAt(0).toUpperCase();
  }
}
const pad = (n) => String(n).padStart(2, "0");
function fmtTime(ts) {
  const d = new Date(ts);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
function fmtDay(ts) {
  const d = new Date(ts);
  const today = new Date();
  const y = new Date(Date.now() - 864e5);
  if (d.toDateString() === today.toDateString()) return "Hôm nay";
  if (d.toDateString() === y.toDateString()) return "Hôm qua";
  return `${pad(d.getDate())}/${pad(d.getMonth() + 1)}/${d.getFullYear()}`;
}
function fmtShort(ts) {
  if (!ts) return "";
  const d = new Date(ts);
  return d.toDateString() === new Date().toDateString() ? fmtTime(ts) : `${pad(d.getDate())}/${pad(d.getMonth() + 1)}`;
}
const thread = (key) => S.threads.get(key);

// ---------- lọc theo nhãn ----------
function allowedKeys() {
  const sel = S.settings.selectedLabels || [];
  if (!sel.length) return null;
  const set = new Set();
  for (const l of S.labels) if (sel.includes(l.id)) l.conversations.forEach((k) => set.add(k));
  return set;
}

// ---------- render: trạng thái ----------
function renderStatus(st = {}) {
  S.status = st.status || S.status;
  if (st.me) S.me = st.me;
  const needLogin = ["logged_out", "qr", "qr_loading", "scanned", "idle"].includes(S.status);
  $("login").classList.toggle("hidden", !needLogin);
  $("main").classList.toggle("hidden", needLogin);

  const btn = $("btnQr");
  const img = $("qrImg");
  const msg = $("loginMsg");
  btn.disabled = false;
  btn.textContent = "Lấy mã QR đăng nhập";
  if (S.status === "qr" && st.qr) {
    img.src = st.qr;
    img.style.display = "block";
    msg.textContent = "Mở Zalo trên điện thoại → Quét mã QR.";
    btn.textContent = "Tạo mã mới";
  } else if (S.status === "qr_loading") {
    msg.textContent = st.message || "Đang tạo mã QR...";
    btn.disabled = true;
  } else if (S.status === "scanned") {
    msg.textContent = `Đã quét bởi ${st.name || ""}. Hãy bấm "Đăng nhập" trên điện thoại.`;
    btn.disabled = true;
  } else if (S.status === "logged_out") {
    img.style.display = "none";
    msg.textContent = st.message || "Quét mã QR bằng ứng dụng Zalo trên điện thoại.";
    // tự lấy mã QR lần đầu, đỡ phải bấm nút
    if (!S._autoQr && !st.message) {
      S._autoQr = true;
      btn.disabled = true;
      bb.invoke("login:qr");
    }
  } else if (S.status === "idle") {
    msg.textContent = "Đang khởi động...";
    btn.disabled = true;
  }

  const dot = $("dot");
  dot.className = "dot " + (S.status === "connected" ? "on" : ["connecting", "reconnecting"].includes(S.status) ? "warn" : "");

  const banner = $("banner");
  const bannerBtn = $("bannerBtn");
  if (["kicked", "disconnected"].includes(S.status)) {
    banner.classList.remove("hidden");
    bannerBtn.disabled = false;
    $("bannerText").textContent = st.message || "Mất kết nối Zalo.";
  } else if (S.status === "reconnecting" || S.status === "connecting") {
    banner.classList.remove("hidden");
    bannerBtn.disabled = true;
    $("bannerText").textContent = st.message || "Đang tự kết nối lại Zalo...";
  } else {
    bannerBtn.disabled = false;
    banner.classList.add("hidden");
  }
}

// ---------- render: nhãn ----------
/** Thẻ đặc biệt "Khác": tích vào thì hiện cả hội thoại mục Ưu tiên lẫn Khác của Zalo */
function othersChip() {
  const chip = el("label", "chip chip-others");
  const cb = el("input");
  cb.type = "checkbox";
  cb.checked = !!S.settings.showOthers;
  cb.onchange = () => {
    S.settings.showOthers = cb.checked;
    bb.invoke("settings:set", { showOthers: cb.checked });
  };
  const c = el("span", "c");
  c.style.background = "#adb5bd";
  chip.append(cb, c, el("span", "t", "Khác"));
  chip.title = "Hiện cả tin nhắn mục Ưu tiên và Khác của Zalo";
  return chip;
}

function renderLabels() {
  const box = $("labelList");
  box.innerHTML = "";
  box.appendChild(othersChip());
  if (!S.labels.length) {
    box.appendChild(el("span", "empty-labels", "Chưa có thẻ phân loại (tạo trong Zalo)."));
    return;
  }
  const sel = S.settings.selectedLabels || [];
  for (const l of S.labels) {
    const chip = el("label", "chip");
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = sel.includes(l.id);
    cb.onchange = () => {
      const cur = new Set(S.settings.selectedLabels || []);
      cb.checked ? cur.add(l.id) : cur.delete(l.id);
      S.settings.selectedLabels = [...cur];
      bb.invoke("settings:set", { selectedLabels: S.settings.selectedLabels });
      renderTabs();
      renderList();
    };
    const c = el("span", "c");
    c.style.background = l.color || "#0068ff";
    chip.append(cb, c, el("span", "t", (l.emoji ? l.emoji + " " : "") + l.text));
    chip.title = l.text;
    box.appendChild(chip);
  }
}

// ---------- render: tab ----------
function visibleTabKeys() {
  const allow = allowedKeys();
  return (S.settings.openTabs || []).filter(
    (key) => thread(key) && (!allow || allow.has(key) || key === S.settings.activeTab)
  );
}

function renderTabs() {
  const strip = $("tabStrip");
  strip.innerHTML = "";
  for (const key of visibleTabKeys()) {
    const t = thread(key);
    const tab = el("div", "tab" + (key === S.settings.activeTab && !S.listMode ? " active" : ""));
    const a = el("div", "ava sm");
    setAva(a, t.avatar, t.name);
    tab.append(a, el("span", "t", t.name));
    if (t.unread && key !== S.settings.activeTab) tab.append(el("span", "u", t.unread > 9 ? "9+" : t.unread));
    const x = el("button", "x", "×");
    x.title = "Đóng tab";
    x.onclick = (e) => {
      e.stopPropagation();
      bb.invoke("tab:close", key);
    };
    tab.append(x);
    tab.title = t.name;
    tab.onclick = () => openThread(key);
    strip.appendChild(tab);
    if (tab.classList.contains("active")) tab.scrollIntoView({ inline: "nearest", block: "nearest" });
  }
  $("btnList").classList.toggle("active", S.listMode);
  const active = !S.listMode && thread(S.settings.activeTab);
  renderHeader(active);
  $("listView").classList.toggle("hidden", !S.listMode);
  $("msgView").classList.toggle("hidden", S.listMode);
}

// ---------- render: tiêu đề hội thoại (giống Zalo) ----------
function labelsOf(key) {
  return S.labels.filter((l) => l.conversations.includes(key));
}
function setGroupAva(node, t) {
  const avs = t.memberAvatars || [];
  node.innerHTML = "";
  node.style.backgroundImage = "";
  if (t.avatar && !avs.length) return setAva(node, t.avatar, t.name);
  if (!avs.length) return setAva(node, "", t.name);
  node.textContent = "";
  node.classList.add("grp");
  const n = Math.min(avs.length, 4);
  node.dataset.n = n;
  avs.slice(0, 4).forEach((u) => {
    const i = el("img");
    i.src = u;
    node.appendChild(i);
  });
}
function renderHeader(t) {
  const av = $("headAva");
  av.className = "ava lg";
  av.innerHTML = "";
  delete av.dataset.n;
  const sub = $("headSub");
  sub.innerHTML = "";
  if (!t) {
    setAva(av, S.me?.avatar, S.me?.name);
    $("headName").textContent = S.me?.name || "Danika x TeamPTS - Chatbox";
    sub.appendChild(el("span", "muted small", "Zalo • xem & trả lời"));
    return;
  }
  if (t.isGroup) setGroupAva(av, t);
  else setAva(av, t.avatar, t.name);
  $("headName").textContent = t.name;
  if (t.isGroup && t.memberCount) {
    const mc = el("span", "members");
    mc.innerHTML = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="8" r="4"/><path d="M4 21c0-4 4-6 8-6s8 2 8 6"/></svg>';
    mc.append(` ${t.memberCount} thành viên`);
    sub.appendChild(mc);
  }
  for (const l of labelsOf(t.key)) {
    if (sub.childNodes.length) sub.appendChild(el("span", "sep"));
    const tag = el("span", "tag");
    const ic = el("span", "tag-ic");
    ic.style.background = l.color || "#e03131";
    tag.append(ic, el("span", null, l.text));
    sub.appendChild(tag);
  }
}

function applyLabelsHidden() {
  $("labelsBox").classList.toggle("hidden", !!S.settings.labelsHidden);
}
bb.on("chat:labelsHidden", (h) => {
  S.settings.labelsHidden = h;
  applyLabelsHidden();
});

/** Icon nhóm trước tên: màu theo thẻ phân loại của nhóm; không có thẻ -> trắng viền đen */
function groupIcon(key) {
  const l = labelsOf(key)[0];
  const fill = l?.color || "#ffffff";
  const stroke = l ? fill : "#111111";
  const span = el("span", "gicon");
  span.innerHTML =
    `<svg width="16" height="13" viewBox="0 0 24 20" fill="${fill}" stroke="${stroke}" stroke-width="1.6" stroke-linejoin="round">` +
    `<circle cx="8" cy="6" r="3.6"/><circle cx="16.5" cy="6.5" r="3"/>` +
    `<path d="M1.5 18.5c0-3.8 2.9-6.3 6.5-6.3s6.5 2.5 6.5 6.3z"/><path d="M14.6 18.5c0-2.6-.8-4.4-2.1-5.6 1.2-.6 2.5-.9 4-.9 3.3 0 6 2.2 6 6.5z"/></svg>`;
  if (l) span.title = l.text;
  return span;
}

// ---------- render: danh sách ----------
function renderList() {
  if (!S.listMode) return;
  const box = $("threadList");
  box.innerHTML = "";
  const q = $("search").value.trim().toLowerCase();
  const allow = allowedKeys();
  const items = [...S.threads.values()]
    .filter((t) => (!allow || allow.has(t.key)) && (!q || t.name.toLowerCase().includes(q)))
    .sort((a, b) => (b.pinned ? 1 : 0) - (a.pinned ? 1 : 0) || b.lastTs - a.lastTs)
    .slice(0, 300);
  if (!items.length) {
    box.appendChild(el("div", "list-empty", S.threads.size ? "Không có hội thoại phù hợp." : "Chưa có hội thoại. Tin nhắn mới sẽ xuất hiện ở đây."));
    return;
  }
  for (const t of items) {
    const row = el("div", "thread" + (t.unread ? " unread" : ""));
    const a = el("div", "ava");
    if (t.isGroup) setGroupAva(a, t);
    else setAva(a, t.avatar, t.name);
    const info = el("div", "info");
    const nameEl = el("div", "name");
    if (t.isGroup) nameEl.appendChild(groupIcon(t.key));
    nameEl.appendChild(document.createTextNode(t.name));
    info.append(nameEl, el("div", "last", t.lastText || ""));
    const meta = el("div", "meta");
    meta.append(el("div", null, fmtShort(t.lastTs)));
    if (t.unread) meta.append(el("span", "u", t.unread > 99 ? "99+" : t.unread));
    meta.append(pinButton(t));
    row.classList.toggle("pinned", !!t.pinned);
    row.append(a, info, meta);
    row.onclick = () => openThread(t.key);
    row.onmouseenter = () => (hoveredThread = t.key);
    row.onmouseleave = () => hoveredThread === t.key && (hoveredThread = null);
    box.appendChild(row);
  }
}

/** Nút ghim ở góc phải mỗi hội thoại (đồng bộ ghim với Zalo) */
let hoveredThread = null;
// để chuột lên một hội thoại trong danh sách rồi bấm G -> ghim / bỏ ghim
document.addEventListener("keydown", async (e) => {
  if (!S.listMode || !hoveredThread || e.code !== "KeyG" || e.ctrlKey || e.altKey || e.metaKey || e.repeat) return;
  e.preventDefault();
  try {
    await bb.invoke("thread:pin", hoveredThread);
  } catch (err) {
    alert("Không ghim được: " + cleanErr(err));
  }
});
function pinButton(t) {
  const b = el("button", "pin" + (t.pinned ? " on" : ""));
  b.title = t.pinned ? "Bỏ ghim hội thoại (G)" : "Ghim hội thoại (G)";
  b.innerHTML =
    '<svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><path d="M16 3l5 5-2 1-3.5 3.5.5 5-1.5 1.5-4-4-5.5 5.5L4 20l5.5-5.5-4-4L7 9l5 .5L15.5 6z"/></svg>';
  b.onclick = async (e) => {
    e.stopPropagation();
    b.disabled = true;
    try {
      await bb.invoke("thread:pin", t.key);
    } catch (err) {
      alert("Không ghim được: " + cleanErr(err));
    }
    b.disabled = false;
  };
  return b;
}

// ---------- render: tin nhắn ----------
function renderMessages(stickBottom = true) {
  const box = $("messages");
  const nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
  box.innerHTML = "";
  const t = thread(S.settings.activeTab);
  if (!t) {
    box.appendChild(el("div", "msg-empty", "Chọn một hội thoại (☰) để bắt đầu."));
    return;
  }
  if (!S.messages.length) box.appendChild(el("div", "msg-empty", "Chưa có tin nhắn được lưu cho hội thoại này."));
  let lastDay = "";
  let lastFrom = null;
  for (const m of S.messages) {
    const day = fmtDay(m.ts);
    if (day !== lastDay) {
      const d = el("div", "day");
      d.appendChild(el("span", null, day));
      box.appendChild(d);
      lastDay = day;
      lastFrom = null;
    }
    const row = el("div", "row " + (m.isSelf ? "self" : "other"));
    const firstOfGroup = !m.isSelf && m.from !== lastFrom;
    lastFrom = m.isSelf ? "__me" : m.from;
    const kind = m.sticker ? " sticker" : m.image ? " media" : "";
    const b = el("div", "bubble" + kind + (m.pending ? " pending" : ""));
    if (m.sticker) {
      const img = el("img");
      img.alt = "";
      b.appendChild(img);
      img.onerror = () => console.warn("sticker load fail", m.sticker.id, img.src);
      img.onload = () => (stickBottom || distFromBottom() < 200) && (box.scrollTop = box.scrollHeight);
      stickerUrl(m.sticker).then((u) => {
        if (u) img.src = u;
        else {
          console.warn("sticker no url", JSON.stringify(m.sticker));
          img.replaceWith(document.createTextNode("[Sticker]"));
        }
      });
    } else if (m.image) {
      const img = el("img");
      img.src = m.image;
      img.loading = "lazy";
      img.onerror = () => m.thumb && img.src !== m.thumb && (img.src = m.thumb);
      img.onclick = () => bb.invoke("open:url", m.image);
      img.onload = () => stickBottom && (box.scrollTop = box.scrollHeight);
      b.appendChild(img);
      if (m.text && m.text !== "[Hình ảnh]") b.appendChild(el("div", "cap", m.text));
    } else if (m.link) {
      b.appendChild(linkCard(m.link));
    } else {
      appendLinkified(b, m.text);
    }
    b.appendChild(el("span", "time", fmtTime(m.ts)));
    if (!String(m.msgId).startsWith("tmp-")) b.appendChild(heartButton(m));
    if (m.isSelf) {
      row.appendChild(b);
    } else {
      // tin của người khác: avatar bên trái (chỉ ở tin đầu của mỗi lượt), tên trong bong bóng (nhóm)
      if (t.isGroup && firstOfGroup) b.prepend(el("div", "sender-in", senderName(m)));
      const line = el("div", "line");
      const av = el("div", "ava msg-ava" + (firstOfGroup ? "" : " ghost"));
      if (firstOfGroup) setAva(av, senderAvatar(t, m), senderName(m) || t.name);
      line.append(av, b);
      row.appendChild(line);
    }
    box.appendChild(row);
  }
  if (stickBottom || nearBottom) box.scrollTop = box.scrollHeight;
  fetchMissingUsers();
}

// ---------- thông tin người gửi (tên, avatar) ----------
S.users = {};
const missingUsers = new Set();
const requestedUsers = new Set();
function senderName(m) {
  return S.users[m.from]?.name || m.fromName || "";
}
function senderAvatar(t, m) {
  if (!t.isGroup) return t.avatar;
  const u = S.users[m.from];
  if (!u && m.from && !requestedUsers.has(m.from)) missingUsers.add(m.from);
  return u?.avatar || "";
}
async function fetchMissingUsers() {
  if (!missingUsers.size) return;
  const ids = [...missingUsers];
  missingUsers.clear();
  ids.forEach((i) => requestedUsers.add(i));
  const got = await bb.invoke("users:get", ids);
  if (got && Object.keys(got).length) {
    Object.assign(S.users, got);
    renderMessages(false);
  }
}
bb.on("zalo:users", (u) => {
  Object.assign(S.users, u);
  const t = thread(S.settings.activeTab);
  if (t?.isGroup && S.messages.some((m) => u[m.from])) renderMessages(false);
});

// ---------- liên kết: bấm để mở bằng trình duyệt mặc định ----------
const URL_RE = /\bhttps?:\/\/[^\s<>"']+/gi;
function linkEl(href, text, cls = "lnk") {
  const a = el("a", cls, text);
  a.href = href;
  a.title = href;
  a.onclick = (e) => {
    e.preventDefault();
    e.stopPropagation();
    bb.invoke("open:url", href);
  };
  return a;
}
function appendLinkified(parent, text) {
  let last = 0;
  for (const mt of String(text || "").matchAll(URL_RE)) {
    let url = mt[0].replace(/[),.;!?]+$/, ""); // bỏ dấu câu dính cuối link
    if (mt.index > last) parent.appendChild(document.createTextNode(text.slice(last, mt.index)));
    parent.appendChild(linkEl(url, url));
    last = mt.index + url.length;
  }
  if (last < String(text || "").length) parent.appendChild(document.createTextNode(text.slice(last)));
}
function linkCard(l) {
  const card = el("div", "link-card");
  card.appendChild(linkEl(l.href, l.href, "lnk url"));
  if (l.thumb) {
    const img = el("img", "lthumb");
    img.src = l.thumb;
    img.onerror = () => img.remove();
    img.onclick = () => bb.invoke("open:url", l.href);
    card.appendChild(img);
  }
  // không lặp lại tiêu đề nếu Zalo chỉ gửi tiêu đề = chính đường link
  if (l.title && l.title !== l.href && !/^https?:\/\//i.test(l.title)) card.appendChild(linkEl(l.href, l.title, "ltitle"));
  if (l.domain) card.appendChild(linkEl(l.href, l.domain, "ldomain"));
  return card;
}

// ---------- thả tim ----------
function heartButton(m) {
  const reactors = m.reactors || [];
  const mine = reactors.includes(S.me?.id || "me");
  const btn = el("button", "heart" + (reactors.length ? " has" : "") + (mine ? " mine" : ""));
  btn.title = mine ? "Bạn đã thả tim" : "Thả tim";
  btn.append(el("span", "ic", reactors.length ? "❤️" : "♡"));
  if (reactors.length > 1) btn.append(el("span", "n", String(reactors.length)));
  btn.onclick = async (e) => {
    e.stopPropagation();
    if (btn.disabled) return;
    btn.disabled = true;
    btn.classList.add("pop");
    try {
      m.reactors = await bb.invoke("react", S.settings.activeTab, m.msgId);
      btn.replaceWith(heartButton(m));
    } catch (err) {
      btn.disabled = false;
      btn.classList.remove("pop");
      const msg = String(err?.message || err).replace(/^Error invoking remote method 'react': (Error: )?/, "");
      alert("Không thả tim được: " + msg);
    }
  };
  return btn;
}

// ---------- hành động ----------
async function openThread(key) {
  S.listMode = false;
  S.settings.activeTab = key;
  if (!S.settings.openTabs.includes(key)) S.settings.openTabs.push(key);
  await bb.invoke("thread:open", key);
  S.messages = await bb.invoke("messages:get", key);
  renderTabs();
  renderMessages(true);
  $("input").focus();
}

async function sendCurrent() {
  const input = $("input");
  const text = input.value.trim();
  const key = S.settings.activeTab;
  if (!key) return;
  if (pendingImages.length) {
    // gửi ảnh đã dán (kèm chữ nếu có)
    const images = pendingImages.splice(0);
    renderPending();
    input.value = "";
    autoGrow();
    try {
      await bb.invoke("send:images", key, text, images.map(({ base64, mime, width, height }) => ({ base64, mime, width, height })));
    } catch (e) {
      pendingImages.push(...images);
      renderPending();
      input.value = text;
      alert("Không gửi được ảnh: " + cleanErr(e));
    }
    return;
  }
  if (!text) return;
  input.value = "";
  autoGrow();
  const temp = { msgId: "tmp-" + Date.now(), ts: Date.now(), isSelf: true, text, pending: true };
  S.messages.push(temp);
  renderMessages(true);
  try {
    const sent = await bb.invoke("send", key, text);
    const i = S.messages.indexOf(temp);
    if (i >= 0) {
      if (S.messages.some((m) => m.msgId === sent.msgId)) S.messages.splice(i, 1);
      else S.messages[i] = sent;
    }
  } catch (e) {
    temp.pending = false;
    temp.text = "⚠️ Gửi lỗi: " + text;
    input.value = text;
    alert("Không gửi được tin: " + (e?.message || e));
  }
  renderMessages(true);
}

function autoGrow() {
  const i = $("input");
  i.style.height = "auto";
  i.style.height = Math.min(i.scrollHeight, 120) + "px";
}

// ---------- sự kiện từ main ----------
bb.on("zalo:state", (st) => renderStatus(st));
bb.on("zalo:labels", (labels) => {
  S.labels = labels;
  renderLabels();
  renderTabs();
  renderList();
});
bb.on("zalo:thread", (t) => {
  S.threads.set(t.key, t);
  renderTabs();
  renderList();
});
bb.on("zalo:message", ({ key, msg, thread: t }) => {
  S.threads.set(key, t);
  if (key === S.settings.activeTab) {
    if (!S.messages.some((m) => m.msgId === msg.msgId)) {
      S.messages.push(msg);
      S.messages.sort((a, b) => a.ts - b.ts);
      renderMessages(false);
    }
  }
  renderTabs();
  renderList();
});
bb.on("zalo:threads", (threads) => {
  // danh sách đã lọc (bỏ hội thoại mục "Khác")
  S.threads = new Map(threads.map((t) => [t.key, t]));
  renderTabs();
  renderList();
});
bb.on("zalo:reaction", ({ key, msgId, reactors }) => {
  if (key !== S.settings.activeTab) return;
  const m = S.messages.find((x) => x.msgId === msgId);
  if (!m) return;
  m.reactors = reactors;
  renderMessages(false);
});
bb.on("zalo:tabs", async ({ openTabs, activeTab }) => {
  const changed = activeTab !== S.settings.activeTab;
  S.settings.openTabs = openTabs;
  S.settings.activeTab = activeTab;
  if (changed) {
    S.messages = activeTab ? await bb.invoke("messages:get", activeTab) : [];
    renderMessages(true);
  }
  if (!activeTab) S.listMode = true;
  else if (changed) S.listMode = false;
  renderTabs();
  renderList();
});

// ---------- UI events ----------
$("btnQr").onclick = () => {
  $("btnQr").disabled = true;
  bb.invoke("login:qr");
};
$("bannerBtn").onclick = () => bb.invoke("login:retry");
$("btnOpenPc").onclick = () => bb.invoke("zalo:openPc", S.listMode ? null : S.settings.activeTab);
$("btnClearLabels").onclick = () => {
  S.settings.selectedLabels = [];
  bb.invoke("settings:set", { selectedLabels: [] });
  renderLabels();
  renderTabs();
  renderList();
};
$("btnList").onclick = () => toggleList();
bb.on("chat:toggleList", () => toggleList());
function toggleList() {
  S.listMode = !S.listMode;
  if (!S.listMode && !S.settings.activeTab) S.listMode = true;
  renderTabs();
  renderList();
  if (S.listMode) $("search").focus();
  else $("input").focus();
}
$("btnList").title = "Danh sách hội thoại (Ctrl+Q)";
$("search").oninput = renderList;
$("btnSend").onclick = sendCurrent;
$("input").addEventListener("input", () => {
  autoGrow();
  updateQrSuggest();
});
$("input").addEventListener("keydown", (e) => {
  // gợi ý phím tắt đang mở: ↑ ↓ để chọn, Enter để chèn
  if (qrState.open && ["ArrowDown", "ArrowUp"].includes(e.key)) {
    e.preventDefault();
    const n = qrState.items.length;
    qrState.idx = (qrState.idx + (e.key === "ArrowDown" ? 1 : -1) + n) % n;
    renderQrSuggest();
    return;
  }
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
    e.preventDefault();
    if (qrState.open) return applyQuickReply(qrState.items[qrState.idx]);
    if (expandExactShortcut()) return;
    sendCurrent();
    return;
  }
  if (e.key === " " && !e.isComposing && expandExactShortcut()) e.preventDefault();
});

// =====================================================================
// Phím tắt tin nhắn mẫu: gõ /phimtat rồi Space/Enter để chèn
// =====================================================================
const qrState = { list: [], open: false, items: [], idx: 0 };
function currentToken() {
  const i = $("input");
  const before = i.value.slice(0, i.selectionStart);
  const m = before.match(/(^|\s)(\/\S*)$/);
  return m ? { token: m[2], start: before.length - m[2].length, end: i.selectionStart } : null;
}
function replaceToken(tok, text) {
  const i = $("input");
  i.value = i.value.slice(0, tok.start) + text + i.value.slice(tok.end);
  i.selectionStart = i.selectionEnd = tok.start + text.length;
  autoGrow();
  closeQrSuggest();
}
function expandExactShortcut() {
  const tok = currentToken();
  if (!tok) return false;
  const hit = qrState.list.find((x) => x.key.toLowerCase() === tok.token.toLowerCase());
  if (!hit) return false;
  replaceToken(tok, hit.text);
  return true;
}
function applyQuickReply(item) {
  const tok = currentToken();
  if (item && tok) replaceToken(tok, item.text);
  $("input").focus();
}
function updateQrSuggest() {
  const tok = currentToken();
  if (!tok || !qrState.list.length) return closeQrSuggest();
  const q = tok.token.toLowerCase();
  const items = qrState.list
    .filter((x) => x.key.toLowerCase().startsWith(q) || (q.length > 1 && x.key.toLowerCase().includes(q.slice(1))))
    .slice(0, 8);
  if (!items.length) return closeQrSuggest();
  qrState.items = items;
  qrState.idx = Math.min(qrState.idx, items.length - 1);
  qrState.open = true;
  renderQrSuggest();
}
function renderQrSuggest() {
  const box = $("qrSuggest");
  box.innerHTML = "";
  box.classList.remove("hidden");
  qrState.items.forEach((it, i) => {
    const row = el("div", "qr-row" + (i === qrState.idx ? " active" : ""));
    row.append(el("span", "k", it.key), el("span", "t", it.text));
    row.onmousedown = (e) => {
      e.preventDefault();
      applyQuickReply(it);
    };
    box.appendChild(row);
  });
}
function closeQrSuggest() {
  qrState.open = false;
  qrState.idx = 0;
  $("qrSuggest").classList.add("hidden");
}
$("input").addEventListener("blur", () => setTimeout(closeQrSuggest, 150));
bb.on("settings:quickReplies", (l) => (qrState.list = l || []));
bb.invoke("qr:list").then((l) => (qrState.list = l || []));

// ---------- PgUp ở danh sách hội thoại: lên lại đầu danh sách ----------
document.addEventListener("keydown", (e) => {
  if (e.key !== "PageUp" || !S.listMode) return;
  e.preventDefault();
  $("listView").scrollTo({ top: 0, behavior: "smooth" });
});

// ---------- Mũi tên xuống tin nhắn mới nhất ----------
let unseenBelow = 0;
const distFromBottom = () => {
  const b = $("messages");
  return b.scrollHeight - b.scrollTop - b.clientHeight;
};
function updateToBottom() {
  const far = distFromBottom() > 150;
  if (!far) unseenBelow = 0;
  $("toBottom").classList.toggle("hidden", !far);
  const badge = $("toBottomBadge");
  badge.classList.toggle("hidden", !unseenBelow);
  badge.textContent = unseenBelow > 99 ? "99+" : String(unseenBelow);
}
$("messages").addEventListener("scroll", updateToBottom, { passive: true });
$("toBottom").onclick = () => {
  const b = $("messages");
  b.scrollTo({ top: b.scrollHeight, behavior: "smooth" });
  unseenBelow = 0;
  updateToBottom();
};
bb.on("zalo:message", ({ key, msg }) => {
  if (key !== S.settings.activeTab || msg.isSelf) return;
  if (distFromBottom() > 150) unseenBelow++;
  updateToBottom();
});
bb.on("zalo:tabs", () => setTimeout(() => ((unseenBelow = 0), updateToBottom()), 50));

// ---------- Option (bánh răng) & Dark mode ----------
$("btnOptions").onclick = () => bb.invoke("options:open");
function applyTheme(dark) {
  document.body.classList.toggle("dark", !!dark);
  dark ? Snow.start() : Snow.stop();
}

// ---------- Tuyết rơi nhẹ khi bật Dark mode ----------
const Snow = (() => {
  const cv = $("snow");
  const ctx = cv.getContext("2d");
  let flakes = [];
  let raf = 0;
  let running = false;
  function resize() {
    const dpr = devicePixelRatio || 1;
    cv.width = innerWidth * dpr;
    cv.height = innerHeight * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  function make(randomY) {
    return {
      x: Math.random() * innerWidth,
      y: randomY ? Math.random() * innerHeight : -5,
      r: 0.6 + Math.random() * 1.6,
      vy: 0.25 + Math.random() * 0.6,
      drift: Math.random() * Math.PI * 2,
      a: 0.35 + Math.random() * 0.5,
    };
  }
  function frame() {
    ctx.clearRect(0, 0, innerWidth, innerHeight);
    for (const f of flakes) {
      f.drift += 0.01;
      f.x += Math.sin(f.drift) * 0.3;
      f.y += f.vy;
      if (f.y > innerHeight + 5 || f.x < -5 || f.x > innerWidth + 5) Object.assign(f, make(false));
      ctx.globalAlpha = f.a;
      ctx.fillStyle = "#ffffff";
      ctx.beginPath();
      ctx.arc(f.x, f.y, f.r, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
    raf = requestAnimationFrame(frame);
  }
  addEventListener("resize", () => running && resize());
  // cửa sổ ẩn thì dừng vẽ cho đỡ tốn CPU
  document.addEventListener("visibilitychange", () => {
    if (!running) return;
    if (document.hidden) cancelAnimationFrame(raf);
    else raf = requestAnimationFrame(frame);
  });
  return {
    start() {
      if (running) return;
      running = true;
      resize();
      const n = Math.round((innerWidth * innerHeight) / 9000); // ~40 bông cho cửa sổ 460x760
      flakes = Array.from({ length: Math.max(25, Math.min(n, 90)) }, () => make(true));
      cv.classList.remove("hidden");
      raf = requestAnimationFrame(frame);
    },
    stop() {
      running = false;
      cancelAnimationFrame(raf);
      ctx.clearRect(0, 0, innerWidth, innerHeight);
      cv.classList.add("hidden");
    },
  };
})();
bb.on("settings:theme", applyTheme);
// Ctrl+Tab / Ctrl+Shift+Tab: đổi qua lại các hội thoại đang mở (main gửi sang)
bb.on("chat:cycle", (dir) => {
  const keys = visibleTabKeys();
  if (!keys.length) return;
  const cur = S.listMode ? -1 : keys.indexOf(S.settings.activeTab);
  const next = cur === -1 ? (dir > 0 ? 0 : keys.length - 1) : (cur + dir + keys.length) % keys.length;
  openThread(keys[next]);
});

// ---------- khởi tạo ----------
// =====================================================================
// Ảnh dán từ clipboard
// =====================================================================
const pendingImages = [];
const cleanErr = (e) => String(e?.message || e).replace(/^Error invoking remote method '[^']+': (Error: )?/, "");

function renderPending() {
  const box = $("pending");
  box.innerHTML = "";
  box.classList.toggle("hidden", !pendingImages.length);
  pendingImages.forEach((im, i) => {
    const pi = el("div", "pi");
    const img = el("img");
    img.src = im.dataUrl;
    const x = el("button", null, "×");
    x.title = "Bỏ ảnh";
    x.onclick = () => {
      pendingImages.splice(i, 1);
      renderPending();
    };
    pi.append(img, x);
    box.appendChild(pi);
  });
}

function addImageFile(file) {
  const reader = new FileReader();
  reader.onload = () => {
    const dataUrl = reader.result;
    const img = new Image();
    img.onload = () => {
      pendingImages.push({
        dataUrl,
        base64: dataUrl.split(",")[1],
        mime: file.type || "image/png",
        width: img.naturalWidth,
        height: img.naturalHeight,
      });
      renderPending();
      $("input").focus();
    };
    img.src = dataUrl;
  };
  reader.readAsDataURL(file);
}

$("input").addEventListener("paste", (e) => {
  const files = [...(e.clipboardData?.items || [])]
    .filter((it) => it.kind === "file" && it.type.startsWith("image/"))
    .map((it) => it.getAsFile())
    .filter(Boolean);
  if (!files.length) return;
  e.preventDefault();
  if (!S.settings.activeTab) return alert("Hãy mở một hội thoại trước khi dán ảnh.");
  files.forEach(addImageFile);
});
// kéo-thả ảnh vào cửa sổ chat
document.addEventListener("dragover", (e) => e.preventDefault());
document.addEventListener("drop", (e) => {
  e.preventDefault();
  if (!S.settings.activeTab) return;
  [...(e.dataTransfer?.files || [])].filter((f) => f.type.startsWith("image/")).forEach(addImageFile);
});

// =====================================================================
// Sticker
// =====================================================================
const stickerCache = new Map();
// ảnh sticker của Zalo lấy thẳng theo id, không cần gọi API (không phụ thuộc lúc đăng nhập xong)
const stickerDirectUrl = (id) => `https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=${id}&size=130`;
function stickerUrl(s) {
  if (!s?.id) return Promise.resolve("");
  if (!stickerCache.has(s.id)) {
    stickerCache.set(
      s.id,
      bb
        .invoke("stickers:detail", [s.id])
        .then((r) => r?.[0]?.url || stickerDirectUrl(s.id))
        .catch(() => stickerDirectUrl(s.id))
    );
  }
  return stickerCache.get(s.id);
}

// =====================================================================
// Bảng chọn Emoji / Sticker
// =====================================================================
const EMOJI = {
  "Cảm xúc": "😀 😃 😄 😁 😆 😅 🤣 😂 🙂 😉 😊 😇 🥰 😍 🤩 😘 😗 😚 😋 😛 😜 🤪 😝 🤑 🤗 🤭 🤫 🤔 🤐 🤨 😐 😑 😶 😏 😒 🙄 😬 😌 😔 😪 🤤 😴 😷 🤒 🤕 🤢 🤮 🥵 🥶 🥴 😵 🤯 🤠 🥳 😎 🤓 🧐 😕 😟 🙁 😮 😯 😲 😳 🥺 😦 😧 😨 😰 😥 😢 😭 😱 😖 😣 😞 😓 😩 😫 🥱 😤 😡 😠 🤬 😈 👿 💀 💩 🤡 👻 👽 🤖",
  "Cử chỉ": "👍 👎 👌 🤌 ✌️ 🤞 🤟 🤘 🤙 👈 👉 👆 👇 ☝️ ✋ 🤚 🖐️ 🖖 👋 👏 🙌 👐 🤲 🤝 🙏 ✍️ 💪 🫶 🫰",
  "Trái tim": "❤️ 🧡 💛 💚 💙 💜 🖤 🤍 🤎 💔 ❣️ 💕 💞 💓 💗 💖 💘 💝 💟 💋 💯 💢 💥 💫 💦 💨 🔥 ✨ ⭐ 🌟",
  "Đồ vật": "🎉 🎊 🎁 🎈 🎂 🍰 🌹 🌸 💐 🌷 🌻 ☕ 🍵 🍺 🍻 🥂 🍷 🍕 🍔 🍜 🍚 🍎 🍉 📷 📸 💻 📱 ☎️ 💰 💵 📌 📎 ✅ ❌ ⚠️ ❓ ❗ ⏰ 🚗 ✈️ 🏠",
};
const recentEmoji = () => JSON.parse(localStorage.getItem("recentEmoji") || "[]");

function insertAtCursor(text) {
  const i = $("input");
  const s = i.selectionStart ?? i.value.length;
  const e = i.selectionEnd ?? i.value.length;
  i.value = i.value.slice(0, s) + text + i.value.slice(e);
  i.selectionStart = i.selectionEnd = s + text.length;
  i.focus();
  autoGrow();
}

function renderEmoji() {
  const box = $("pickEmoji");
  box.innerHTML = "";
  const groups = { "Gần đây": recentEmoji().join(" "), ...EMOJI };
  for (const [title, list] of Object.entries(groups)) {
    if (!list) continue;
    box.appendChild(el("div", "pick-title", title));
    const grid = el("div", "emo-grid");
    for (const em of list.split(" ").filter(Boolean)) {
      const b = el("button", "emo", em);
      b.onclick = () => {
        insertAtCursor(em);
        const r = [em, ...recentEmoji().filter((x) => x !== em)].slice(0, 16);
        localStorage.setItem("recentEmoji", JSON.stringify(r));
      };
      grid.appendChild(b);
    }
    box.appendChild(grid);
  }
}

function stickerGrid(list) {
  const grid = el("div", "st-grid");
  for (const s of list) {
    if (!s.url) continue;
    const b = el("button", "st");
    b.title = s.text || "";
    const img = el("img");
    img.src = s.url;
    img.loading = "lazy";
    b.appendChild(img);
    b.onclick = async () => {
      const key = S.settings.activeTab;
      if (!key) return alert("Hãy mở một hội thoại trước.");
      togglePicker(false);
      try {
        await bb.invoke("send:sticker", key, { id: s.id, cateId: s.cateId, type: s.type, url: s.url, text: s.text });
      } catch (e) {
        alert("Không gửi được sticker: " + cleanErr(e));
      }
    };
    grid.appendChild(b);
  }
  return grid;
}

async function renderStickers(keyword) {
  const box = $("stickerGrid");
  box.innerHTML = "";
  const recent = await bb.invoke("stickers:recent");
  if (recent.length && !keyword) {
    box.appendChild(el("div", "pick-title", "Gần đây"));
    box.appendChild(stickerGrid(recent));
  }
  const kw = keyword || "hi";
  box.appendChild(el("div", "pick-title", keyword ? `Kết quả "${keyword}"` : "Gợi ý"));
  const loading = el("div", "pick-empty", "Đang tải sticker...");
  box.appendChild(loading);
  const list = await bb.invoke("stickers:search", kw);
  loading.remove();
  if (!list.length) box.appendChild(el("div", "pick-empty", "Không tìm thấy sticker."));
  else box.appendChild(stickerGrid(list));
}

const STICKER_KW = ["hi", "ok", "haha", "yêu", "cảm ơn", "buồn", "giận", "chúc mừng", "ngủ", "xin lỗi"];
$("stickerKw").append(
  ...STICKER_KW.map((k) => {
    const b = el("button", null, k);
    b.onclick = () => {
      $("stickerSearch").value = k;
      renderStickers(k);
    };
    return b;
  })
);
let stTimer = null;
$("stickerSearch").addEventListener("input", (e) => {
  clearTimeout(stTimer);
  stTimer = setTimeout(() => renderStickers(e.target.value.trim()), 400);
});

let pickerTab = "emoji";
let stickersLoaded = false;
function showPickerTab(tab) {
  pickerTab = tab;
  document.querySelectorAll(".ptab").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
  $("pickEmoji").classList.toggle("hidden", tab !== "emoji");
  $("pickSticker").classList.toggle("hidden", tab !== "sticker");
  if (tab === "sticker" && !stickersLoaded) {
    stickersLoaded = true;
    renderStickers("");
  }
}
function togglePicker(force) {
  const p = $("picker");
  const open = force ?? p.classList.contains("hidden");
  p.classList.toggle("hidden", !open);
  $("btnEmoji").classList.toggle("active", open);
  if (open) {
    renderEmoji();
    showPickerTab(pickerTab);
  }
}
document.querySelectorAll(".ptab").forEach((b) => (b.onclick = () => showPickerTab(b.dataset.tab)));
$("btnEmoji").onclick = (e) => {
  e.stopPropagation();
  togglePicker();
};
document.addEventListener("mousedown", (e) => {
  if (!$("picker").contains(e.target) && e.target !== $("btnEmoji")) togglePicker(false);
});

// ---------- khởi tạo (tải dữ liệu) ----------
(async () => {
  const st = await bb.invoke("state:get");
  S.me = st.me;
  S.settings = { ...S.settings, ...st.settings };
  S.labels = st.labels || [];
  for (const t of st.threads) S.threads.set(t.key, t);
  S.listMode = !S.settings.activeTab;
  renderStatus({ status: st.status, qr: st.qr });
  applyLabelsHidden();
  applyTheme(st.settings?.darkMode);
  renderLabels();
  renderTabs();
  renderList();
  if (S.settings.activeTab) {
    S.messages = await bb.invoke("messages:get", S.settings.activeTab);
    renderMessages(true);
  }
})();
