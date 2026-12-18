# Danika x TeamPTS - Chatbox (Bong Bóng Chat cho Zalo PC)

Bong bóng chat nổi trên màn hình (kiểu Messenger chat head) cho Zalo trên Windows & macOS, xem và trả lời nhanh mà không cần mở Zalo PC.
Ứng dụng dùng Electron và thư viện [`zca-js`](https://github.com/RFS-ADRENO/zca-js), chạy hoàn toàn cục bộ trên máy, **không cần server**.

> ⚠️ `zca-js` là thư viện **không chính thức**. Dùng nó có thể vi phạm điều khoản của Zalo và có rủi ro bị khoá tài khoản. Nên thử bằng tài khoản phụ trước.

---

## 1. Xuất 2 Bộ cài Phát hành (Đã làm rối & mã hoá mã nguồn mức cao)

Toàn bộ quá trình build chạy qua [`scripts/build-release.js`](scripts/build-release.js):
- Giữ nguyên mã nguồn gốc trong `src/`, chỉ làm rối bản sao trên thư mục trung gian rồi đóng gói vào `app.asar` (kèm kiểm tra toàn vẹn `asar integrity`).
- Mức bảo vệ mã nguồn: **RC4 String Array Encryption**, **Control Flow Flattening**, **Dead Code Injection**, **Self-Defending**, **Split Strings**, **Hexadecimal Identifiers**, và xoá toàn bộ chú thích HTML/CSS.

### Bộ cài 1: Windows 10/11 (`.exe`)
Chạy trên máy Windows:
```powershell
npm.cmd run dist:win
```
- Xuất ra: `dist\Danika-x-TeamPTS-Chatbox-Windows-Setup-1.0.0.exe`
- **Không đòi quyền Run as Admin (UAC):** Bộ cài chạy ở chế độ người dùng chuẩn (`requestedExecutionLevel: "asInvoker"`, `perMachine: false`), tự cài vào `%LOCALAPPDATA%\Programs\BongBongChat`.
- **Tự tạo Shortcut Desktop & Start Menu:** Tạo lối tắt `Danika x TeamPTS - Chatbox` ngoài màn hình Desktop.
- **Màn hình Finish mở App ngay:** Khi cài xong, bảng thông báo hoàn tất có sẵn tuỳ chọn **"Mở Danika x TeamPTS - Chatbox ngay"** để khởi chạy ứng dụng lập tức.

### Bộ cài 2: macOS (`.dmg` — Apple Silicon `arm64` & Intel `x64`)
Chạy trực tiếp ngay trên Windows hoặc trên máy Mac:
```powershell
npm.cmd run dist:mac
```
- Xuất trực tiếp 2 file ảnh đĩa chuẩn Apple UDIF (`UDZO` nén zlib + HFS+ / HFSX giữ nguyên phân quyền POSIX `0755`, symlinks, chữ ký Mach-O ad-hoc và `ElectronAsarIntegrity`):
  - `dist\Danika-x-TeamPTS-Chatbox-macOS-1.0.0-arm64.dmg` (cho Mac chip Apple Silicon M1/M2/M3/M4)
  - `dist\Danika-x-TeamPTS-Chatbox-macOS-1.0.0-x64.dmg` (cho Mac chip Intel)
- Trên macOS, mở file `.dmg`, kéo **`Danika x TeamPTS - Chatbox.app`** thả vào **`Applications`** rồi mở ứng dụng: ở lần chạy đầu tiên ứng dụng sẽ **tự động tạo Shortcut `Danika x TeamPTS - Chatbox` ra ngoài màn hình Desktop**.
- Ngoài ra vẫn có sẵn workflow [`.github/workflows/build-installers.yml`](.github/workflows/build-installers.yml) nếu muốn build trên máy chủ macOS của GitHub Actions.

> **Lưu ý về chữ ký số (Code Signing):**
> Bộ cài trên Windows được cấu hình `asInvoker` nên khi nhấp đúp cài đặt bình thường sẽ **không** hiện hộp thoại UAC đòi quyền Admin. Tuy nhiên, nếu tải file từ Internet về máy mới mà chưa gắn chữ ký số trả phí của Microsoft (*Authenticode Certificate*) hoặc Apple (*Apple Developer ID + Notarization*), hệ điều hành có thể hiện thông báo SmartScreen / Gatekeeper cho ứng dụng chưa ký số. Để tắt hoàn toàn cảnh báo này cho người dùng tải từ Internet, cần ký số bằng chứng chỉ chính hãng (`CSC_LINK` và `CSC_KEY_PASSWORD`).

---

## 2. Chạy bản phát triển (Windows)

```powershell
npm.cmd install     # lần đầu
```

Sau đó nhấp đúp **`BongBongChat.bat`**. Nếu cần xem log trực tiếp trên cửa sổ dòng lệnh, dùng `BongBongChat-debug.bat`.

Lần đầu mở app, cửa sổ chat sẽ hiện mã QR để quét bằng Zalo trên điện thoại. Phiên đăng nhập được mã hoá bằng `safeStorage` tại `%APPDATA%\bong-bong-chat\session.bin` (trên macOS là `~/Library/Application Support/bong-bong-chat/session.bin`).

---

## 3. Cấu trúc dự án

| Đường dẫn | Vai trò |
|---|---|
| `src/main.js` | Tiến trình chính: bong bóng, cửa sổ chat, Option, phím tắt, khay hệ thống, tạo Shortcut macOS |
| `src/zalo.js` | Kết nối Zalo (`zca-js`), tin nhắn thời gian thực, ghim hội thoại, thả tim, nhãn dán, gửi ảnh |
| `src/zaloPc.js` | Đồng bộ đóng/mở với Zalo PC trên cả Windows (`Zalo.exe`) và macOS (`Zalo.app`) |
| `src/store.js` | Lưu trữ cục bộ (`data.json`) và mã hoá phiên đăng nhập (`session.bin`) |
| `src/renderer/` | Giao diện bong bóng, cửa sổ chat nhanh (hỗ trợ Dark mode tuyết rơi) và bảng Option |
| `scripts/build-release.js` | Script làm rối mã nguồn mức cao (RC4) và đóng gói `.exe` / `.dmg` |
| `assets/installer.nsh` | Tuỳ chỉnh bộ cài Windows NSIS (cài Per-User không cần Admin + màn hình Finish mở App ngay) |
| `.github/workflows/build-installers.yml` | Workflow tự động xuất bộ cài `.exe` và `.dmg` trên GitHub Actions |
