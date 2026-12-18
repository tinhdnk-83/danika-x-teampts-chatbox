// Kiểm tra nhanh: thư viện zca-js tải được và tạo được mã QR (không đăng nhập)
import { Zalo, LoginQRCallbackEventType } from "zca-js";

const timer = setTimeout(() => {
  console.log("TIMEOUT");
  process.exit(2);
}, 30000);

new Zalo({ checkUpdate: false, logging: false })
  .loginQR({}, (evt) => {
    if (evt.type === LoginQRCallbackEventType.QRCodeGenerated) {
      console.log("QR_OK length=" + evt.data.image.length);
      clearTimeout(timer);
      evt.actions.abort();
      setTimeout(() => process.exit(0), 300);
    }
  })
  .catch((e) => {
    console.log("ERR", e?.message || e);
  });
