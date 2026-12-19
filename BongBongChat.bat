@echo off
if exist "%LOCALAPPDATA%\Programs\BongBongChat\BongBongChat.exe" (
  start "" "%LOCALAPPDATA%\Programs\BongBongChat\BongBongChat.exe"
  exit /b 0
)
if exist "%LOCALAPPDATA%\BongBongChat\rust-target\release\bong-bong-chat.exe" (
  start "" "%LOCALAPPDATA%\BongBongChat\rust-target\release\bong-bong-chat.exe"
  exit /b 0
)
echo Chua co ban bien dich Rust, dang build...
cd /d "%~dp0"
node scripts\build-rust-installer.js
start "" "%LOCALAPPDATA%\BongBongChat\rust-target\release\bong-bong-chat.exe"
