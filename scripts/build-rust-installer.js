#!/usr/bin/env node
/**
 * Đóng gói bộ cài Windows siêu nhẹ (Rust + Tauri v2 Native Binary -> NSIS .exe ~2MB):
 * - Cài chế độ người dùng chuẩn (RequestExecutionLevel user / asInvoker -> không bật UAC đòi Admin)
 * - Tự động dọn dẹp các tệp Electron cũ (~280MB) nếu nâng cấp từ bản v1.0.0
 * - Tự tạo Shortcut "Danika x TeamPTS - Chatbox" ra Desktop & Start Menu
 * - Hiển thị màn hình Finish tích sẵn "Mở Danika x TeamPTS - Chatbox ngay"
 */
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const ROOT = path.resolve(__dirname, "..");
const TAURI_DIR = path.join(ROOT, "src-tauri");
const TARGET_DIR = path.join(process.env.LOCALAPPDATA || os.tmpdir(), "BongBongChat", "rust-target");
const WORK_DIR = path.join(process.env.LOCALAPPDATA || os.tmpdir(), "BongBongChat", "rust-installer-work");
const DIST_DIR = path.join(ROOT, "dist");

function findMakensis() {
  const cacheRoot = path.join(process.env.LOCALAPPDATA || "", "electron-builder", "Cache");
  if (fs.existsSync(cacheRoot)) {
    for (const d of fs.readdirSync(cacheRoot)) {
      if (d.startsWith("nsis-")) {
        const sub = path.join(cacheRoot, d);
        for (const inner of fs.readdirSync(sub)) {
          const cand = path.join(sub, inner, "makensis.exe");
          if (fs.existsSync(cand)) return cand;
        }
      }
    }
  }
  return "makensis.exe";
}

function main() {
  console.log("1. Biên dịch mã máy Rust + Tauri v2 (Release LTO + Strip)...");
  const buildRes = spawnSync("cargo", ["build", "--release"], {
    cwd: TAURI_DIR,
    env: { ...process.env, CARGO_TARGET_DIR: TARGET_DIR },
    stdio: "inherit",
  });
  if (buildRes.status !== 0) {
    process.exit(buildRes.status || 1);
  }

  const exeSrc = path.join(TARGET_DIR, "release", "bong-bong-chat.exe");
  if (!fs.existsSync(exeSrc)) {
    throw new Error("Không tìm thấy bong-bong-chat.exe sau khi build");
  }
  const exeSizeMb = (fs.statSync(exeSrc).size / (1024 * 1024)).toFixed(2);
  console.log(`   [OK] Nhị phân Rust gốc: ${exeSrc} (${exeSizeMb} MB)`);

  fs.rmSync(WORK_DIR, { recursive: true, force: true });
  fs.mkdirSync(WORK_DIR, { recursive: true });
  fs.mkdirSync(DIST_DIR, { recursive: true });

  const stagedExe = path.join(WORK_DIR, "BongBongChat.exe");
  const stagedIco = path.join(WORK_DIR, "icon.ico");
  fs.copyFileSync(exeSrc, stagedExe);
  fs.copyFileSync(path.join(TAURI_DIR, "icons", "icon.ico"), stagedIco);

  const outSetupWork = path.join(WORK_DIR, "Danika-x-TeamPTS-Chatbox-Windows-Setup-2.0.0.exe");
  const nsiPath = path.join(WORK_DIR, "installer.nsi");

  const nsiContent = `\uFEFFUnicode true
SetCompressor zlib

!include "MUI2.nsh"
!include "FileFunc.nsh"

!define APP_NAME "Danika x TeamPTS - Chatbox"
!define APP_EXE "BongBongChat.exe"
!define APP_VERSION "2.0.0"
!define UNINST_KEY "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\BongBongChat.Zalo"

Name "\${APP_NAME}"
OutFile "${outSetupWork.replace(/\\/g, "\\\\")}"
InstallDir "$LOCALAPPDATA\\Programs\\BongBongChat"
RequestExecutionLevel user
BrandingText "\${APP_NAME} v\${APP_VERSION} (Rust Native)"

!define MUI_ICON "${stagedIco.replace(/\\/g, "\\\\")}"
!define MUI_UNICON "${stagedIco.replace(/\\/g, "\\\\")}"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_INSTFILES

Function LaunchInstalledApp
  Exec '"\$INSTDIR\\\${APP_EXE}"'
FunctionEnd

!define MUI_FINISHPAGE_TITLE "Hoàn tất cài đặt Danika x TeamPTS - Chatbox v2.0 (Rust)"
!define MUI_FINISHPAGE_TEXT "Phiên bản Rust siêu nhẹ đã được cài đặt thành công và đã tự tạo Shortcut ngoài màn hình Desktop.$\\r$\\n$\\r$\\nNhấn Finish để hoàn tất."
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Mở Danika x TeamPTS - Chatbox ngay"
!define MUI_FINISHPAGE_RUN_FUNCTION "LaunchInstalledApp"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Function .onInit
  SetShellVarContext current
  ReadEnvStr $0 "LOCALAPPDATA"
  StrCmp $0 "" 0 +2
  StrCpy $0 "$PROFILE\\AppData\\Local"
  StrCpy $INSTDIR "$0\\Programs\\BongBongChat"
FunctionEnd

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "Install"
  ; Đóng tiến trình cũ đang chạy (nếu có) trước khi cập nhật file .exe
  nsExec::ExecToStack 'taskkill /F /IM BongBongChat.exe'
  nsExec::ExecToStack 'taskkill /F /IM bong-bong-chat.exe'
  Sleep 400

  SetOutPath "$INSTDIR"

  ; Dọn dẹp rác Electron v1.0.0 cũ (~280MB) nếu đang nâng cấp đè lên thư mục cũ
  RMDir /r "$INSTDIR\\resources"
  RMDir /r "$INSTDIR\\locales"
  Delete "$INSTDIR\\*.pak"
  Delete "$INSTDIR\\*.dll"
  Delete "$INSTDIR\\*.bin"
  Delete "$INSTDIR\\icudtl.dat"
  Delete "$INSTDIR\\LICENSES.chromium.html"
  Delete "$INSTDIR\\LICENSE.electron.txt"
  Delete "$INSTDIR\\vk_swiftshader_icd.json"
  Delete "$INSTDIR\\Uninstall BongBongChat.exe"

  File "${stagedExe.replace(/\\/g, "\\\\")}"
  File "${stagedIco.replace(/\\/g, "\\\\")}"

  WriteUninstaller "$INSTDIR\\Uninstall.exe"

  ; Tự động tạo Shortcut Desktop & Start Menu
  CreateShortCut "$DESKTOP\\\${APP_NAME}.lnk" "$INSTDIR\\\${APP_EXE}" "" "$INSTDIR\\\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\\\${APP_NAME}.lnk" "$INSTDIR\\\${APP_EXE}" "" "$INSTDIR\\\${APP_EXE}" 0

  ; Ghi thông tin gỡ cài đặt chuẩn Per-User (HKCU)
  WriteRegStr HKCU "\${UNINST_KEY}" "DisplayName" "\${APP_NAME}"
  WriteRegStr HKCU "\${UNINST_KEY}" "DisplayVersion" "\${APP_VERSION}"
  WriteRegStr HKCU "\${UNINST_KEY}" "Publisher" "Danika x TeamPTS"
  WriteRegStr HKCU "\${UNINST_KEY}" "DisplayIcon" "$INSTDIR\\\${APP_EXE}"
  WriteRegStr HKCU "\${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "\${UNINST_KEY}" "UninstallString" '"$INSTDIR\\Uninstall.exe"'
  WriteRegDWORD HKCU "\${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "\${UNINST_KEY}" "NoRepair" 1
  \${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "\${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  nsExec::ExecToStack 'taskkill /F /IM BongBongChat.exe'
  Sleep 400
  Delete "$DESKTOP\\\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\\\${APP_NAME}.lnk"
  DeleteRegValue HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Run" "BongBongChat"
  DeleteRegKey HKCU "\${UNINST_KEY}"
  Delete "$INSTDIR\\BongBongChat.exe"
  Delete "$INSTDIR\\icon.ico"
  Delete "$INSTDIR\\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
`;

  fs.writeFileSync(nsiPath, nsiContent, "utf8");
  const makensis = findMakensis();
  console.log("2. Đóng gói bộ cài NSIS (.exe):", makensis);
  const nsisRes = spawnSync(makensis, ["-INPUTCHARSET", "UTF8", nsiPath], { stdio: "inherit" });
  if (nsisRes.status !== 0) {
    process.exit(nsisRes.status || 1);
  }

  const finalSetup = path.join(DIST_DIR, "Danika-x-TeamPTS-Chatbox-Windows-Setup-2.0.0.exe");
  fs.copyFileSync(outSetupWork, finalSetup);
  const setupMb = (fs.statSync(finalSetup).size / (1024 * 1024)).toFixed(2);
  console.log(`3. [HOÀN TẤT] Bộ cài siêu nhẹ: ${finalSetup} (${setupMb} MB)`);
}

main();
