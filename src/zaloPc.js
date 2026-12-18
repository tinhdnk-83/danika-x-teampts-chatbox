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
  const candidates = [
    path.join(process.env.LOCALAPPDATA || "", "Programs", "Zalo", "Zalo.exe"),
    path.join(process.env.ProgramFiles || "C:\\Program Files", "Zalo", "Zalo.exe"),
    path.join(process.env["ProgramFiles(x86)"] || "C:\\Program Files (x86)", "Zalo", "Zalo.exe"),
  ];
  return candidates.find((p) => {
    try {
      return fs.statSync(p).isFile();
    } catch {
      return false;
    }
  });
}

function isZaloRunning() {
  if (IS_MAC) {
    return new Promise((resolve) => {
      execFile("pgrep", ["-x", "Zalo"], (err, stdout) => {
        resolve(!err && Boolean((stdout || "").trim()));
      });
    });
  }
  return new Promise((resolve) => {
    execFile(
      "tasklist",
      ["/FI", `IMAGENAME eq ${PROCESS_NAME}`, "/NH", "/FO", "CSV"],
      { windowsHide: true },
      (err, stdout) => {
        if (err) return resolve(false);
        resolve(stdout.toLowerCase().includes(`"${PROCESS_NAME.toLowerCase()}"`));
      }
    );
  });
}

class ZaloPcWatcher extends EventEmitter {
  constructor(intervalMs = 2000) {
    super();
    this.intervalMs = intervalMs;
    this.running = null; // chưa biết
    this.timer = null;
  }

  start() {
    const tick = async () => {
      const now = await isZaloRunning();
      if (now !== this.running) {
        const prev = this.running;
        this.running = now;
        this.emit(now ? "started" : "stopped", { initial: prev === null });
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
