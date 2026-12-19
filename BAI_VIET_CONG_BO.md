# [CHIA SẺ MIỄN PHÍ] Danika x TeamPTS - Chatbox v2.0 (Rust Native): Bong Bóng Chat siêu nhẹ ~13MB RAM cho Zalo PC (Windows & macOS)

Chào mọi người,
Team mình xin chia sẻ **miễn phí 100%** bản nâng cấp lớn **Danika x TeamPTS - Chatbox v2.0 (Pure Rust + Tauri v2 Native)** — ứng dụng **bong bóng chat nổi trên màn hình** (giống Messenger Chat Head) giúp bạn xem và trả lời tin nhắn Zalo cực nhanh ngay khi đang làm Photoshop / Lightroom mà không cần chuyển cửa sổ liên tục qua Zalo PC.

Ứng dụng hỗ trợ cả **Windows 10/11** và **macOS (Apple Silicon & Intel)**, chạy hoàn toàn **cục bộ trên máy bạn (không qua server trung gian)**.

---

## ⚡ Điểm mới đột phá ở bản v2.0 (Viết lại 100% bằng Rust)

- **Siêu nhẹ RAM — giảm hơn 95% bộ nhớ:** Khi treo bong bóng làm việc, toàn bộ ứng dụng chỉ chạy **1 tiến trình duy nhất (~13 MB Private RAM / ~28 MB Working Set)** thay vì ~450–640 MB như bản Electron v1.0, hoàn toàn không ngốn RAM của Photoshop / Premiere.
- **Bộ cài `.exe` chỉ ~2 MB, khởi động tức thì (0.2 giây):** Biên dịch trực tiếp ra mã máy gốc, tự động giải phóng giao diện ngầm sau 45 giây khi đóng cửa sổ chat nhanh.
- **Bền bỉ cả ngày:** Tự động phục hồi kết nối mượt mà khi Zalo xoay phiên socket sau nhiều giờ treo máy liên tục và không bị mất bong bóng khi bấm `Win + D`.

---

## ✨ Tính năng nổi bật

- **Bong bóng chat nổi gọn nhẹ (66px):**
  - Luôn hiển thị trên cùng, kéo thả tự do 60fps và tự hít vào mép màn hình khi đưa lại gần (< 2cm).
  - Hiển thị avatar người nhắn mới nhất, số tin chưa đọc, chấm trạng thái kết nối, vòng sáng báo tin mới và nút `×` tắt nhanh.
- **Cửa sổ chat nhanh đa nhiệm:**
  - Lọc theo **Thẻ phân loại** của Zalo (chọn thẻ nào chỉ hiện tin của thẻ đó) + tuỳ chọn hiện mục **Khác**.
  - Hiển thị đầy đủ **nhãn dán (sticker)**, **dán ảnh trực tiếp (`Ctrl+V`)**, **thả tim** đồng bộ 2 chiều với Zalo PC, mở link trực tiếp sang trình duyệt.
  - Hỗ trợ **ghim hội thoại**, xem **avatar ghép nhóm & màu thẻ phân loại**, nút **cuộn xuống tin mới nhất**.
  - Bấm **Mở Zalo PC** để nhảy thẳng tới đúng đoạn chat đó trên Zalo PC.
- **Đồng bộ 2 chiều với Zalo PC:**
  - Mở app tự mở Zalo PC, mở/tắt Zalo PC tự hiện/ẩn bong bóng (có thể bật/tắt trong khay hệ thống).
- **Bảng Option tiện ích (icon bánh răng ⚙):**
  - **Tin nhắn nhanh (`/shortcut`):** Tạo không giới hạn mẫu câu trả lời nhanh (gõ `/` để gợi ý và chèn ngay).
  - **Dark Mode:** Giao diện tối đồng bộ thanh tiêu đề kèm hiệu ứng tuyết rơi.
  - **Danh sách Phím tắt đầy đủ:**
    - `` ` `` (phím dấu huyền): Mở nhanh cửa sổ chat từ bất kỳ đâu
    - `Esc`: Ẩn cửa sổ chat
    - `Ctrl + Tab` / `Ctrl + Shift + Tab`: Chuyển tab hội thoại
    - `Ctrl + W` (hoặc `Cmd + W` trên Mac): Đóng tab đang chọn
    - `Ctrl + Q`: Bật / tắt danh sách hội thoại
    - `Tab`: Ẩn / hiện thanh Thẻ phân loại
    - Di chuột vào hội thoại + nhấn `G`: Ghim / bỏ ghim hội thoại
    - `PgUp` (trong danh sách): Cuộn nhanh lên đầu danh sách

---

## 📥 Tải về & Cài đặt (Miễn phí)

- **Bản Windows 10/11 (64-bit — Rust Native ~2 MB):** `Danika-x-TeamPTS-Chatbox-Windows-Setup-2.0.0.exe`
  - Cài đặt nhanh ở chế độ người dùng chuẩn (không đòi quyền Admin), tự động nâng cấp & dọn sạch bản v1.0 cũ mà vẫn giữ nguyên phiên đăng nhập, tự tạo Shortcut ngoài Desktop và mở app ngay khi cài xong.
- **Bản macOS Apple Silicon (M1 / M2 / M3 / M4):** `Danika-x-TeamPTS-Chatbox-macOS-1.0.0-arm64.dmg` *(hoặc tự build v2.0 từ `src-tauri` bằng `cargo tauri build`)*
- **Bản macOS Intel:** `Danika-x-TeamPTS-Chatbox-macOS-1.0.0-x64.dmg`
- **Mã nguồn mở (Open Source - MIT License):** `Danika-x-TeamPTS-Chatbox-OpenSource-2.0.0.zip` — GitHub: https://github.com/tinhdnk-83/danika-x-teampts-chatbox

*(Lưu ý khi tải từ Internet: Do app phát hành miễn phí chưa mua chứng chỉ ký số trả phí của Microsoft/Apple, Windows SmartScreen hoặc macOS Gatekeeper có thể hiện thông báo hỏi xác nhận ở lần mở đầu tiên — bạn có thể tự kiểm tra hoặc tự build lại từ mã nguồn mở trên GitHub).*

---

## 🔒 Bảo mật & Miễn trừ trách nhiệm (Vui lòng đọc kỹ)

1. **Hoàn toàn cục bộ, không thu thập dữ liệu:** Ứng dụng chạy 100% trên máy tính của bạn, không có máy chủ trung gian, không gửi tin nhắn hay cookie đăng nhập ra ngoài. Phiên đăng nhập được mã hoá bằng cơ chế bảo mật hệ điều hành (Windows DPAPI).
2. **Phần mềm độc lập:** Đây là dự án cộng đồng miễn phí do **Danika x TeamPTS** phát triển, **không liên kết, không đại diện và không phải sản phẩm chính thức của Zalo / VNG**.
3. **Giao thức không chính thức:** Việc dùng công cụ bên thứ 3 có thể không nằm trong điều khoản sử dụng của Zalo và tiềm ẩn rủi ro bị đăng xuất phiên hoặc hạn chế tài khoản. Khuyến khích bạn trải nghiệm trước bằng tài khoản phụ và tự chịu trách nhiệm khi sử dụng.

### ⚠️ Đánh giá rủi ro & Nguyên tắc dùng an toàn
- **Mức rủi ro thực tế khi nhắn tin thủ công bình thường:** Nguy cơ văng phiên (`3000`/`3003`) ở mức **thấp – trung bình (~5% – 15%)**, nguy cơ khoá tài khoản ở mức **thấp (~1% – 5%)** do app hoàn toàn không có tính năng spam, không gửi tin hàng loạt, nhận tin qua socket thời gian thực và chỉ cập nhật nền 5 phút/lần. Tuy nhiên rủi ro **không bao giờ bằng 0%**.
- **Lưu ý để giữ tài khoản an toàn nhất:**
  1. Không mở thêm **Zalo Web trên trình duyệt** khi đang chạy app (tránh trùng phiên).
  2. Không đăng xuất và quét QR đăng nhập lại nhiều lần liên tiếp trong ngày.
  3. Không gửi tin nhắn giống hệt nhau liên tục tới nhiều người trong thời gian ngắn (dễ dính bộ lọc spam).
  4. Nên thử nghiệm trước trên **tài khoản phụ** trước khi dùng cho tài khoản chính quan trọng.

Chúc mọi người làm việc hiệu quả và mượt máy hơn với **Danika x TeamPTS - Chatbox v2.0**!
