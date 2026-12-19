# Danika x TeamPTS - Chatbox v2.0 (Pure Rust + Tauri v2 Native)

Bong bóng chat nổi trên màn hình (kiểu Messenger Chat Head) cho Zalo PC trên Windows & macOS, giúp xem và trả lời tin nhắn nhanh mà không cần chuyển cửa sổ liên tục qua Zalo PC.

Phiên bản **v2.0.0** được viết lại **100% bằng ngôn ngữ hệ thống Rust + Tauri v2**, loại bỏ hoàn toàn nhân Node.js, Electron và thư viện `zca-js`, chạy trực tiếp bằng mã máy gốc (native binary) cục bộ trên máy tính — **không cần server trung gian**.

> ⚠️ Ứng dụng sử dụng giao thức Zalo Web **không chính thức**. Việc sử dụng công cụ bên thứ 3 có thể không nằm trong điều khoản dịch vụ của Zalo và tiềm ẩn rủi ro đăng xuất phiên hoặc khoá tài khoản. Nên thử bằng tài khoản phụ trước.

---

## 🚀 Hiệu năng đột phá ở bản v2.0.0 (Rust Native vs Electron v1.0)

| Chỉ số thực tế (đo trực tiếp trên Windows 10/11) | Bản v1.0 (Electron + Node.js) | Bản v2.0 (Pure Rust + Tauri v2) | Mức tối ưu |
|---|---|---|---|
| **RAM chiếm dụng khi chạy nền (Private RAM)** | ~448.5 MB | **~13.2 MB** | **Giảm 97.1%** |
| **RAM tổng (Working Set)** | ~641.8 MB | **~27.8 MB** | **Giảm 95.7%** |
| **Số tiến trình chạy nền** | 5 tiến trình Chromium/Node | **1 tiến trình duy nhất** | **Gọn hơn 5 lần** |
| **Dung lượng file thực thi / Bộ cài `.exe`** | ~280 MB cài / 117.3 MB bộ cài | **~4.37 MB `.exe` / ~2 MB bộ cài** | **Nhẹ hơn ~98%** |
| **Tốc độ khởi động & kết nối Zalo** | 2.5 – 4 giây | **~0.2 giây (196 ms)** | **Tức thì** |

### Kiến trúc tối ưu RAM chuyên biệt cho máy chạy Photoshop / Lightroom
- **Native Win32 32-bit Per-Pixel Alpha Layered Bubble (`native_bubble.rs`):** Trên Windows, quả bong bóng tròn 66px được vẽ trực tiếp bằng Win32 GDI/DIB 32-bit premultiplied-alpha (`UpdateLayeredWindow`) trong Rust — **0 tiến trình trình duyệt** khi treo bong bóng chờ tin nhắn.
- **Tự động ngủ đông WebView2 sau 45 giây (`Auto-Hibernation`):** Khi người dùng nhấn mở cửa sổ chat nhanh, giao diện WebView2 mới được khởi tạo; sau khi đóng (`Esc` / nút `×`) 45 giây không tương tác, nhân Rust tự huỷ WebView2 để trả lại 100% RAM cho hệ điều hành trong khi kết nối WebSocket Zalo và bong bóng vẫn chạy thời gian thực.
- **Tự động kế thừa phiên đăng nhập cũ:** Tự giải mã và chuyển đổi liền mạch phiên đăng nhập từ bản Electron v1.0 (`session.bin` → `session_rust.bin` mã hoá bằng Windows DPAPI `CryptProtectData`) mà không cần quét lại mã QR.

---

## 1. Xuất Bộ cài Phát hành

### Bộ cài Windows 10/11 siêu nhẹ (`.exe` ~2 MB — Pure Rust Native)
Yêu cầu: Đã cài đặt **Rust (`cargo`, `rustc` MSVC)** và **Node.js** (để gọi script đóng gói NSIS).

```powershell
npm.cmd run dist:rust
```
- Biên dịch mã máy gốc tối ưu kích thước (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`).
- Xuất ra: `dist\Danika-x-TeamPTS-Chatbox-Windows-Setup-2.0.0.exe`
- **Không đòi quyền Run as Admin (UAC):** Cài đặt Per-User (`RequestExecutionLevel user` / `asInvoker`) vào `%LOCALAPPDATA%\Programs\BongBongChat`.
- **Tự dọn rác bản cũ:** Nếu nâng cấp đè lên bản v1.0 Electron, bộ cài tự xoá sạch ~280 MB file Chromium cũ nhưng giữ nguyên 100% dữ liệu & phiên đăng nhập trong `%APPDATA%\bong-bong-chat`.
- **Tự tạo Shortcut Desktop & Start Menu** (`Danika x TeamPTS - Chatbox`) và có sẵn tuỳ chọn **"Mở Danika x TeamPTS - Chatbox ngay"** ở màn hình hoàn tất.

### Bộ cài macOS (`.dmg` — Apple Silicon `arm64` & Intel `x64`)
- **Build bản Rust + Tauri v2 gốc trên máy Mac:**
  ```bash
  cargo install tauri-cli --version "^2"
  cd src-tauri
  cargo tauri build --bundles dmg
  ```
- **Hoặc xuất nhanh gói `.dmg` tương thích đa nền tảng bằng script có sẵn:**
  ```powershell
  npm.cmd run dist:mac
  ```
- Trên macOS, lần đầu chạy ứng dụng sẽ tự tạo Shortcut **`Danika x TeamPTS - Chatbox`** ra màn hình Desktop.

> **Lưu ý về chữ ký số (Code Signing):**
> Bộ cài trên Windows chạy ở quyền `user` (`asInvoker`) nên không hiện hộp thoại UAC đòi quyền Admin. Tuy nhiên, nếu tải file `.exe` / `.dmg` từ Internet về máy mới mà chưa ký chứng chỉ số trả phí của Microsoft (*Authenticode*) hoặc Apple (*Developer ID + Notarization*), SmartScreen / Gatekeeper có thể hỏi xác nhận ở lần mở đầu tiên.

---

## 2. Chạy trực tiếp trên Windows

Nhấp đúp **`BongBongChat.bat`** — script sẽ tự ưu tiên khởi chạy bản thực thi Rust gốc đã cài đặt hoặc bản build mới nhất.

Lần đầu mở app (nếu chưa có phiên cũ), cửa sổ chat sẽ hiện mã QR để quét bằng Zalo trên điện thoại. Phiên đăng nhập được mã hoá trực tiếp bằng khóa bảo mật hệ điều hành Windows DPAPI tại `%APPDATA%\bong-bong-chat\session_rust.bin`.

---

## 3. Cấu trúc dự án

| Đường dẫn | Vai trò |
|---|---|
| `src-tauri/src/main.rs` | Điều phối tiến trình chính Rust/Tauri v2, khay hệ thống, phím tắt toàn cục `` ` ``, cầu nối IPC `window.bb` và ngủ đông WebView2 sau 45s |
| `src-tauri/src/native_bubble.rs` | Bong bóng nổi Native Win32 Layered Window 32-bit alpha (kéo thả 1:1, hít mép 2cm, huy hiệu chưa đọc, vòng sáng tin mới, menu chuột phải) |
| `src-tauri/src/zalo_crypto.rs` | Toàn bộ thuật toán mã hoá Zalo viết bằng Rust (MD5 signkey, AES-128/192/256-CBC, AES-128/256-GCM nonce 16-byte + giải nén zlib) |
| `src-tauri/src/zalo_http.rs` | Cookie jar tuỳ chỉnh, đăng nhập QR & cookie, cùng 12 REST API Zalo (tin nhắn, sticker, thả tim, ghim, nhãn phân loại, mục Khác, upload ảnh đa phần) |
| `src-tauri/src/zalo_ws.rs` | Engine WebSocket nhị phân bất đồng bộ (`tokio-tungstenite`), tự động kết nối lại khi xoay phiên `NORMAL_CLOSURE` (`1000`) |
| `src-tauri/src/zalo_pc.rs` | Đồng bộ đóng/mở 2 chiều với `Zalo.exe` / `Zalo.app` và nhảy thẳng tới hội thoại qua `zalo://conversation?id=...` |
| `src-tauri/src/store.rs` | Lưu trữ `data.json`, bảo mật DPAPI `session_rust.bin` và tự chuyển đổi phiên từ bản Electron v1.0 |
| `ui/` | Giao diện cửa sổ chat nhanh (hỗ trợ Dark mode tuyết rơi, sticker, dán ảnh, tin nhắn nhanh `/`) và bảng Option nhúng trực tiếp vào file `.exe` |
| `scripts/build-rust-installer.js` | Script biên dịch Rust Release LTO và đóng gói bộ cài NSIS `.exe` siêu nhẹ (~2 MB) |
| `src/` & `scripts/build-release.js` | Mã nguồn nhánh v1.0 (Electron) được giữ lại để tham chiếu & đối chiếu tương thích |

---

## 4. Đánh giá rủi ro tài khoản & Nguyên tắc sử dụng an toàn

### Mức độ rủi ro thực tế
- **Dùng bình thường (xem & trả lời thủ công từng hội thoại):**
  - Rủi ro **văng phiên / yêu cầu đăng nhập lại (mã `3000`/`3003`)**: **Thấp – Trung bình (~5% – 15%)**, thường gặp nếu mở thêm Zalo Web trên trình duyệt cùng lúc.
  - Rủi ro **khoá tài khoản**: **Thấp (~1% – 5%)**, nhưng **không bao giờ bằng 0%** do Zalo không chính thức hỗ trợ ứng dụng bên thứ 3.
- **Dùng bất thường (gửi cùng một nội dung liên tục tốc độ cao, đăng xuất/quét QR liên tục trong ngày):**
  - Rủi ro **checkpoint xác minh hoặc khoá tài khoản**: **Cao (30% – 70%+)** do kích hoạt bộ lọc chống spam của Zalo.

### Cơ chế an toàn đã áp dụng trong nhân Rust
- **Không spam / không tự động hoá hàng loạt:** Mọi thao tác gửi tin, gửi ảnh, sticker, thả tim, ghim hội thoại chỉ thực thi khi người dùng bấm thủ công.
- **Không gọi API dồn dập:** Nhận tin hoàn toàn qua WebSocket thời gian thực; đồng bộ nhãn/ghim/mục Khác chỉ chạy **5 phút/lần**; gom nhóm tải avatar/hồ sơ (`600ms` debounce).
- **Xử lý thông minh mã đóng kết nối:** Tự động kết nối lại mượt mà khi máy chủ xoay phiên định kỳ (`1000` / `1006`), nhưng chủ động dừng ngay khi phát hiện trùng phiên (`3000`) hoặc đăng xuất từ điện thoại (`3003`) để bảo vệ tài khoản.

### Nguyên tắc sử dụng để giữ rủi ro thấp nhất
1. **Không mở thêm Zalo Web trên trình duyệt** khi đang chạy ứng dụng (chỉ chạy Zalo PC + app này để tránh trùng phiên `3000`).
2. **Không đăng xuất / quét lại mã QR nhiều lần liên tiếp** trong thời gian ngắn.
3. **Không gửi nội dung giống hệt nhau liên tục** tới nhiều người trong vài giây.
4. **Luôn thử nghiệm trước bằng tài khoản phụ** trước khi dùng cho tài khoản chính quan trọng.
