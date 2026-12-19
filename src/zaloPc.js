// Theo dõi tiến trình Zalo PC (Windows & macOS): phát hiện mở/tắt, mở Zalo, tắt Zalo
const { execFile, spawn } = require("child_process");
const { EventEmitter } = require("events");
const fs = require("fs");
const os = require("os");
const path = require("path");

const IS_MAC = process.platform === "darwin";
const PROCESS_NAME = "Zalo.exe";

function findZaloExe() {
  if (IS_MAC) {
    const macCandidates = [
      "/Applications/Zalo.app",
      path.join(os.homedir(), "Applications", "Zalo.app"),
    ];
    return macCandidates.find((p) => {
      try {
        return fs.statSync(p).isDirectory();
      } catch {
        return false;
      }
    });
  }
  const baseDirs = [
    path.join(process.env.LOCALAPPDATA || "", "Programs", "Zalo"),
    path.join(process.env.ProgramFiles || "C:\\Program Files", "Zalo"),
    path.join(process.env["ProgramFiles(x86)"] || "C:\\Program Files (x86)", "Zalo"),
  ];
  const candidates = baseDirs.map((d) => path.join(d, "Zalo.exe"));
  // Một số bản Zalo PC cài theo thư mục phiên bản: Zalo\Zalo-26.x.x\Zalo.exe
  for (const d of baseDirs) {
    try {
      const subs = fs
        .readdirSync(d, { withFileTypes: true })
        .filter((e) => e.isDirectory() && /^Zalo-/i.test(e.name))
        .map((e) => path.join(d, e.name, "Zalo.exe"))
        .reverse();
      candidates.push(...subs);
    } catch {}
  }
  return candidates.find((p) => {
    try {
      return fs.statSync(p).isFile();
    } catch {
      return false;
    }
  });
}

/** Trả về true/false, hoặc null nếu lệnh kiểm tra tiến trình bị lỗi tạm thời */
function isZaloRunning() {
  if (IS_MAC) {
    return new Promise((resolve) => {
      execFile("pgrep", ["-x", "Zalo"], { timeout: 5000 }, (err, stdout) => {
        if (!err) return resolve(Boolean((stdout || "").trim()));
        if (err.code === 1) return resolve(false);
        resolve(null);
      });
    });
  }
  return new Promise((resolve) => {
    execFile(
      "tasklist",
      ["/FI", `IMAGENAME eq ${PROCESS_NAME}`, "/NH", "/FO", "CSV"],
      { windowsHide: true, timeout: 5000 },
      (err, stdout) => {
        if (err) return resolve(null);
        resolve(stdout.toLowerCase().includes(`"${PROCESS_NAME.toLowerCase()}"`));
      }
    );
  });
}

class ZaloPcWatcher extends EventEmitter {
  constructor(intervalMs = 3000) {
    super();
    this.intervalMs = intervalMs;
    this.running = null; // chưa biết
    this.timer = null;
    this._checking = false;
    this._missCount = 0;
  }

  start() {
    const tick = async () => {
      if (this._checking) return;
      this._checking = true;
      try {
        const now = await isZaloRunning();
        if (now === null) return; // bỏ qua nếu tasklist/pgrep bị nghẽn tạm thời
        if (now === false && this.running === true) {
          // Cần 2 lần kiểm tra liên tiếp không thấy Zalo.exe mới tính là đã tắt (chống nháy/ẩn nhầm bong bóng)
          this._missCount++;
          if (this._missCount < 2) return;
        } else {
          this._missCount = 0;
        }
        if (now !== this.running) {
          const prev = this.running;
          this.running = now;
          this.emit(now ? "started" : "stopped", { initial: prev === null });
        }
      } finally {
        this._checking = false;
      }
    };
    tick();
    this.timer = setInterval(tick, this.intervalMs);
  }

  stop() {
    clearInterval(this.timer);
  }

  launch() {
    const exe = findZaloExe();
    if (!exe) return false;
    if (IS_MAC) {
      spawn("open", ["-a", exe], { detached: true, stdio: "ignore" }).unref();
      return true;
    }
    spawn(exe, [], { detached: true, stdio: "ignore", windowsHide: false }).unref();
    return true;
  }

  /** Tắt Zalo PC: thử đóng nhẹ nhàng trước, sau 4 giây còn chạy thì buộc tắt */
  async kill() {
    if (!(await isZaloRunning())) return;
    if (IS_MAC) {
      await new Promise((r) =>
        execFile("osascript", ["-e", 'tell application "Zalo" to quit'], () => r())
      );
      for (let i = 0; i < 8; i++) {
        await new Promise((r) => setTimeout(r, 500));
        if (!(await isZaloRunning())) return;
      }
      await new Promise((r) => execFile("pkill", ["-x", "Zalo"], () => r()));
      return;
    }
    await new Promise((r) =>
      execFile("taskkill", ["/IM", PROCESS_NAME, "/T"], { windowsHide: true }, () => r())
    );
    for (let i = 0; i < 8; i++) {
      await new Promise((r) => setTimeout(r, 500));
      if (!(await isZaloRunning())) return;
    }
    await new Promise((r) =>
      execFile("taskkill", ["/IM", PROCESS_NAME, "/T", "/F"], { windowsHide: true }, () => r())
    );
  }
}

module.exports = { ZaloPcWatcher, findZaloExe, isZaloRunning };
