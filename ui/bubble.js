const $ = (id) => document.getElementById(id);
const wrap = $("wrap");
let me = null;

function setAvatar(url, name) {
  const el = $("ava");
  if (url) {
    el.style.backgroundImage = `url("${url}")`;
    el.textContent = "";
  } else {
    el.style.backgroundImage = "";
    el.textContent = (name || "Z").trim().charAt(0).toUpperCase();
  }
}

function renderUnread({ total, top, me: m }) {
  if (m) me = m;
  const b = $("badge");
  if (total > 0) {
    b.style.display = "block";
    b.textContent = total > 9 ? "9+" : String(total);
    setAvatar(top?.avatar, top?.name);
    wrap.title = `${top?.name || ""}: ${top?.lastText || ""}`;
  } else {
    b.style.display = "none";
    setAvatar(me?.avatar, me?.name);
    wrap.title = "Danika x TeamPTS - Chatbox";
  }
}

function renderStatus(status) {
  const s = $("status");
  s.className = status === "connected" ? "on" : ["connecting", "reconnecting", "qr", "scanned", "qr_loading"].includes(status) ? "warn" : "";
}

bb.on("zalo:unread", renderUnread);
bb.on("zalo:state", (st) => {
  if (st.me) me = st.me;
  renderStatus(st.status);
});
bb.on("bubble:ping", (thread) => {
  setAvatar(thread.avatar, thread.name);
  wrap.classList.remove("ping");
  void wrap.offsetWidth;
  wrap.classList.add("ping");
});

bb.invoke("state:get").then((st) => {
  me = st.me;
  renderStatus(st.status);
  renderUnread(st.unread || { total: 0, top: null, me });
});

// ----- Nút X: tắt bong bóng (không tắt Zalo PC) -----
const closeBtn = $("close");
closeBtn.addEventListener("pointerdown", (e) => e.stopPropagation());
closeBtn.addEventListener("pointerup", (e) => e.stopPropagation());
closeBtn.addEventListener("click", (e) => {
  e.stopPropagation();
  bb.send("bubble:close");
});

// ----- Kéo thả + click -----
let drag = null;
wrap.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  wrap.setPointerCapture(e.pointerId);
  drag = { sx: e.screenX, sy: e.screenY, wx: window.screenX, wy: window.screenY, moved: false };
});
wrap.addEventListener("pointermove", (e) => {
  if (!drag) return;
  const dx = e.screenX - drag.sx;
  const dy = e.screenY - drag.sy;
  if (!drag.moved && Math.abs(dx) + Math.abs(dy) < 5) return;
  drag.moved = true;
  bb.send("bubble:move", { x: drag.wx + dx, y: drag.wy + dy });
});
wrap.addEventListener("pointerup", () => {
  if (!drag) return;
  if (drag.moved) bb.send("bubble:dragEnd");
  else bb.send("bubble:click");
  drag = null;
});
wrap.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  bb.send("bubble:menu");
});
