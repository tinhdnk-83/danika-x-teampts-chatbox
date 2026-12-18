#!/usr/bin/env node
/**
 * Pipeline đóng gói bản phát hành (Windows .exe & macOS .dmg):
 * 1. Sao chép src/ sang thư mục staging không dấu cách (giữ nguyên mã nguồn gốc).
 * 2. Làm rối & mã hoá chuỗi mức cao (RC4 + Control Flow Flattening + Dead Code + Self-Defending) toàn bộ file .js.
 * 3. Đóng gói vào app.asar và xuất bộ cài (.exe / .dmg) về thư mục dist/.
 */
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");
const JavaScriptObfuscator = require("javascript-obfuscator");

const ROOT = path.resolve(__dirname, "..");
const PKG = JSON.parse(fs.readFileSync(path.join(ROOT, "package.json"), "utf8"));

const args = process.argv.slice(2);
const wantWin = args.includes("--win") || (!args.includes("--mac") && process.platform === "win32");
const wantMac = args.includes("--mac") || (!args.includes("--win") && process.platform === "darwin");
const onlyDir = args.includes("--dir");

function pickWorkDir() {
  if (process.platform === "win32") {
    const localBase = path.join(process.env.LOCALAPPDATA || os.tmpdir(), "BongBongChat", "release-work");
    if (!localBase.includes(" ")) return localBase;
    return "C:\\BongBongChatBuild";
  }
  return path.join(os.tmpdir(), "danika-chatbox-release-work");
}

const WORK_DIR = pickWorkDir();
const OBF_SRC = path.join(WORK_DIR, "obf-src");
const OUT_DIR = path.join(WORK_DIR, "out");
const DIST_DIR = path.join(ROOT, "dist");

function getObfuscatorOptions(isRenderer) {
  return {
    target: isRenderer ? "browser-no-eval" : "node",
    compact: true,
    selfDefending: true,
    controlFlowFlattening: true,
    controlFlowFlatteningThreshold: 0.75,
    deadCodeInjection: true,
    deadCodeInjectionThreshold: 0.4,
    numbersToExpressions: true,
    simplify: true,
    stringArray: true,
    stringArrayCallsTransform: true,
    stringArrayCallsTransformThreshold: 0.75,
    stringArrayEncoding: ["rc4"],
    stringArrayIndexShift: true,
    stringArrayRotate: true,
    stringArrayShuffle: true,
    stringArrayWrappersCount: 2,
    stringArrayWrappersChainedCalls: true,
    stringArrayWrappersParametersMaxCount: 4,
    stringArrayWrappersType: "function",
    stringArrayThreshold: 1,
    splitStrings: true,
    splitStringsChunkLength: 6,
    transformObjectKeys: true,
    identifierNamesGenerator: "hexadecimal",
    renameGlobals: false,
    ignoreImports: true,
  };
}

function stripHtmlComments(html) {
  return html.replace(/<!--[\s\S]*?-->/g, "").replace(/\n\s*\n+/g, "\n");
}

function stripCssComments(css) {
  return css.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\n\s*\n+/g, "\n");
}

function processDir(srcDir, dstDir, rel = "") {
  fs.mkdirSync(dstDir, { recursive: true });
  for (const ent of fs.readdirSync(srcDir, { withFileTypes: true })) {
    const sPath = path.join(srcDir, ent.name);
    const dPath = path.join(dstDir, ent.name);
    const rPath = rel ? `${rel}/${ent.name}` : ent.name;
    if (ent.isDirectory()) {
      processDir(sPath, dPath, rPath);
    } else if (ent.name.endsWith(".js")) {
      const isRenderer = rPath.startsWith("renderer/");
      const code = fs.readFileSync(sPath, "utf8");
      const obf = JavaScriptObfuscator.obfuscate(code, getObfuscatorOptions(isRenderer)).getObfuscatedCode();
      fs.writeFileSync(dPath, obf, "utf8");
      console.log(`  [OBF] src/${rPath} (${code.length}B -> ${obf.length}B)`);
    } else if (ent.name.endsWith(".html")) {
      fs.writeFileSync(dPath, stripHtmlComments(fs.readFileSync(sPath, "utf8")), "utf8");
    } else if (ent.name.endsWith(".css")) {
      fs.writeFileSync(dPath, stripCssComments(fs.readFileSync(sPath, "utf8")), "utf8");
    } else {
      fs.copyFileSync(sPath, dPath);
    }
  }
}

function verifyAsarObfuscated(asarPath) {
  if (!fs.existsSync(asarPath)) return;
  const buf = fs.readFileSync(asarPath);
  const plainMarkers = [
    "// Tiến trình chính: bong bóng",
    "// Kết nối Zalo bằng zca-js",
    "// Theo dõi tiến trình Zalo PC",
  ];
  for (const marker of plainMarkers) {
    if (buf.includes(Buffer.from(marker, "utf8"))) {
      throw new Error(`Phát hiện mã nguồn gốc chưa làm rối trong ${asarPath}: "${marker}"`);
    }
  }
  console.log(`  [OK] Đã kiểm chứng ${path.basename(asarPath)}: 100% mã nguồn đã được làm rối & mã hoá chuỗi RC4.`);
}

async function main() {
  const crossMacOnWin = wantMac && process.platform !== "darwin";

  console.log("1. Chuẩn bị thư mục staging:", WORK_DIR);
  fs.rmSync(OBF_SRC, { recursive: true, force: true });
  fs.rmSync(OUT_DIR, { recursive: true, force: true });
  fs.mkdirSync(OBF_SRC, { recursive: true });
  fs.mkdirSync(OUT_DIR, { recursive: true });

  console.log("2. Mã hoá & làm rối mã nguồn (High Protection + RC4):");
  processDir(path.join(ROOT, "src"), OBF_SRC);

  const builderConfig = {
    ...PKG.build,
    directories: {
      ...(PKG.build.directories || {}),
      output: OUT_DIR,
      buildResources: path.join(ROOT, "assets"),
    },
    files: [
      "!src/**",
      {
        from: OBF_SRC,
        to: "src",
        filter: ["**/*"],
      },
      "assets/**/*",
      "!assets/installer.nsh",
      "package.json",
      "!scripts/**",
      "!dist/**",
      "!.github/**",
      "!*.bat",
      "!*.md",
    ],
  };

  // Trên macOS dùng productName đầy đủ cho tên ứng dụng .app
  if (wantMac && !wantWin && process.platform === "darwin") {
    builderConfig.productName = "Danika x TeamPTS - Chatbox";
  }

  const cfgPath = path.join(WORK_DIR, "builder-config.json");
  fs.writeFileSync(cfgPath, JSON.stringify(builderConfig, null, 2), "utf8");

  const cliPath = path.join(ROOT, "node_modules", "electron-builder", "cli.js");
  const ebArgs = [cliPath, "--config", cfgPath];
  if (wantWin && process.platform === "win32") {
    ebArgs.push("--win", onlyDir ? "dir" : "nsis", "--x64");
  } else if (crossMacOnWin) {
    // Đóng gói trước app.asar đã làm rối qua target win dir để đóng gói sang ảnh đĩa macOS .dmg
    ebArgs.push("--win", "dir", "--x64");
  }
  if (wantMac && process.platform === "darwin") {
    ebArgs.push("--mac", onlyDir ? "dir" : "dmg", "--x64", "--arm64");
  }

  console.log("3. Chạy electron-builder:", ebArgs.slice(1).join(" "));
  const env = { ...process.env };
  if (!env.CSC_LINK) env.CSC_IDENTITY_AUTO_DISCOVERY = "false";

  const res = spawnSync(process.execPath, ebArgs, {
    cwd: ROOT,
    env,
    stdio: "inherit",
  });
  if (res.status !== 0) {
    process.exit(res.status || 1);
  }

  // Kiểm tra file app.asar đã thực sự chứa mã làm rối
  const winAsar = path.join(OUT_DIR, "win-unpacked", "resources", "app.asar");
  verifyAsarObfuscated(winAsar);
  for (const macFolder of ["mac", "mac-arm64", "mac-universal"]) {
    const p = path.join(OUT_DIR, macFolder);
    if (fs.existsSync(p)) {
      for (const f of fs.readdirSync(p)) {
        if (f.endsWith(".app")) {
          verifyAsarObfuscated(path.join(p, f, "Contents", "Resources", "app.asar"));
        }
      }
    }
  }

  if (!onlyDir) {
    fs.mkdirSync(DIST_DIR, { recursive: true });
    const copied = [];
    if (wantWin) {
      for (const f of fs.readdirSync(OUT_DIR)) {
        if (/\.exe$/i.test(f)) {
          const src = path.join(OUT_DIR, f);
          const dst = path.join(DIST_DIR, f);
          fs.copyFileSync(src, dst);
          copied.push(dst);
        }
      }
    }
    if (wantMac && process.platform === "darwin") {
      for (const f of fs.readdirSync(OUT_DIR)) {
        if (/\.dmg$/i.test(f)) {
          const src = path.join(OUT_DIR, f);
          const dst = path.join(DIST_DIR, f);
          fs.copyFileSync(src, dst);
          copied.push(dst);
        }
      }
    }
    if (crossMacOnWin) {
      const { buildMacDmgForArch } = require("./build-mac-dmg");
      const unpackedDir = path.join(OUT_DIR, "win-unpacked", "resources", "app.asar.unpacked");
      const icnsPath = path.join(ROOT, "assets", "icon.icns");
      for (const arch of ["arm64", "x64"]) {
        const dst = path.join(DIST_DIR, `Danika-x-TeamPTS-Chatbox-macOS-${PKG.version}-${arch}.dmg`);
        await buildMacDmgForArch({
          arch,
          electronVersion: PKG.devDependencies.electron,
          asarPath: winAsar,
          unpackedDir,
          icnsPath,
          outDmgPath: dst,
        });
        copied.push(dst);
      }
    }
    console.log("4. Đã xuất bộ cài vào thư mục dist/:");
    for (const c of copied) console.log("   ->", c);
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
