!macro customInstallMode
  # Luôn cài đặt chế độ người dùng hiện tại (%LOCALAPPDATA%\Programs) để không bật hộp thoại đòi quyền Admin (UAC)
  StrCpy $isForceCurrentInstall "1"
!macroend

!define MUI_FINISHPAGE_TITLE "Hoàn tất cài đặt Danika x TeamPTS - Chatbox"
!define MUI_FINISHPAGE_TEXT "Ứng dụng đã được cài đặt thành công và đã tự tạo Shortcut ngoài màn hình Desktop.$\r$\n$\r$\nNhấn Finish để hoàn tất."
!define MUI_FINISHPAGE_RUN_TEXT "Mở Danika x TeamPTS - Chatbox ngay"
