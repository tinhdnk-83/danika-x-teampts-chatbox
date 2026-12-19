const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};

// ---------- tab ----------
document.querySelectorAll(".tab").forEach((b) => {
  b.onclick = () => {
    document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("active", x === b));
    document.querySelectorAll(".pane").forEach((p) => p.classList.toggle("hidden", p.id !== "tab-" + b.dataset.tab));
  };
});

// ---------- 1. About + pháo hoa ----------
const cv = $("fx");
const ctx = cv.getContext("2d");
let parts = [];
let rockets = [];
let animating = false;
function resize() {
  cv.width = innerWidth * devicePixelRatio;
  cv.height = innerHeight * devicePixelRatio;
  ctx.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0);
}
addEventListener("resize", resize);
resize();

const COLORS = ["#ff4d6d", "#ffb703", "#06d6a0", "#118ab2", "#7c3aed", "#ff7b00", "#f72585", "#4cc9f0"];
function explode(x, y) {
  const color = COLORS[(Math.random() * COLORS.length) | 0];
  const n = 70 + ((Math.random() * 40) | 0);
  for (let i = 0; i < n; i++) {
    const a = (Math.PI * 2 * i) / n;
    const sp = 2 + Math.random() * 4;
    parts.push({ x, y, vx: Math.cos(a) * sp, vy: Math.sin(a) * sp, life: 1, color: Math.random() < 0.25 ? "#fff" : color, size: 2 + Math.random() * 1.5 });
  }
}
function launch(count = 7) {
  for (let i = 0; i < count; i++) {
    setTimeout(() => {
      rockets.push({
        x: innerWidth * (0.15 + Math.random() * 0.7),
        y: innerHeight,
        vy: -(8 + Math.random() * 4),
        target: innerHeight * (0.15 + Math.random() * 0.35),
      });
      if (!animating) loop();
    }, i * 260);
  }
}
function loop() {
  animating = true;
  ctx.clearRect(0, 0, innerWidth, innerHeight);
  rockets = rockets.filter((r) => {
    r.y += r.vy;
    r.vy += 0.12;
    ctx.fillStyle = "#ffd166";
    ctx.beginPath();
    ctx.arc(r.x, r.y, 2.5, 0, Math.PI * 2);
    ctx.fill();
    if (r.y <= r.target || r.vy >= 0) {
      explode(r.x, r.y);
      return false;
    }
    return true;
  });
  parts = parts.filter((p) => {
    p.x += p.vx;
    p.y += p.vy;
    p.vy += 0.05;
    p.vx *= 0.985;
    p.vy *= 0.985;
    p.life -= 0.012;
    ctx.globalAlpha = Math.max(p.life, 0);
    ctx.fillStyle = p.color;
    ctx.beginPath();
    ctx.arc(p.x, p.y, p.size, 0, Math.PI * 2);
    ctx.fill();
    return p.life > 0;
  });
  ctx.globalAlpha = 1;
  if (parts.length || rockets.length) requestAnimationFrame(loop);
  else {
    animating = false;
    ctx.clearRect(0, 0, innerWidth, innerHeight);
  }
}
$("btnAbout").onclick = () => {
  const c = $("credit");
  c.classList.add("hidden");
  void c.offsetWidth;
  c.classList.remove("hidden");
  launch(8);
};

// ---------- 2. Phím tắt tin nhắn mẫu ----------
let list = [];
let editing = -1;
function renderList() {
  const box = $("qrList");
  box.innerHTML = "";
  const q = $("qrFilter").value.trim().toLowerCase();
  const items = list.map((x, i) => ({ ...x, i })).filter((x) => !q || x.key.toLowerCase().includes(q) || x.text.toLowerCase().includes(q));
  if (!items.length) {
    box.appendChild(el("div", "empty", list.length ? "Không có phím tắt phù hợp." : "Chưa có phím tắt nào."));
    return;
  }
  for (const it of items) {
    const row = el("div", "qr-item");
    const acts = el("div", "acts");
    const edit = el("button", null, "Sửa");
    edit.onclick = () => {
      editing = it.i;
      $("qrKey").value = it.key;
      $("qrText").value = it.text;
      $("qrSave").textContent = "Lưu thay đổi";
      $("qrCancel").classList.remove("hidden");
      $("qrText").focus();
    };
    const del = el("button", "del", "Xoá");
    del.onclick = async () => {
      if (!confirm(`Xoá phím tắt ${it.key}?`)) return;
      list.splice(it.i, 1);
      list = await bb.invoke("qr:save", list);
      resetForm();
      renderList();
    };
    acts.append(edit, del);
    row.append(el("div", "k", it.key), el("div", "t", it.text), acts);
    box.appendChild(row);
  }
}
function resetForm() {
  editing = -1;
  $("qrKey").value = "";
  $("qrText").value = "";
  $("qrSave").textContent = "Thêm phím tắt";
  $("qrCancel").classList.add("hidden");
}
$("qrSave").onclick = async () => {
  let key = $("qrKey").value.trim().replace(/\s+/g, "");
  const text = $("qrText").value.trim();
  if (!key || !text) return alert("Nhập đủ phím tắt và nội dung.");
  if (!key.startsWith("/")) key = "/" + key;
  const dup = list.findIndex((x) => x.key.toLowerCase() === key.toLowerCase());
  if (dup !== -1 && dup !== editing) return alert(`Phím tắt ${key} đã tồn tại.`);
  if (editing >= 0) list[editing] = { key, text };
  else list.unshift({ key, text });
  list = await bb.invoke("qr:save", list);
  resetForm();
  renderList();
};
$("qrCancel").onclick = resetForm;
$("qrFilter").oninput = renderList;
$("qrText").addEventListener("keydown", (e) => {
  if (e.key === "Enter" && e.ctrlKey) $("qrSave").click();
});

// ---------- 3. Dark mode ----------
function applyTheme(dark) {
  document.body.classList.toggle("dark", !!dark);
  $("darkToggle").checked = !!dark;
}
$("darkToggle").onchange = (e) => bb.invoke("theme:set", e.target.checked);
bb.on("settings:theme", applyTheme);
bb.on("settings:quickReplies", (l) => {
  list = l;
  renderList();
});

// ---------- khởi tạo ----------
(async () => {
  const st = await bb.invoke("state:get");
  applyTheme(st.settings?.darkMode);
  list = await bb.invoke("qr:list");
  renderList();
})();
