@echo off
set ELECTRON_ENABLE_LOGGING=1
set ELECTRON_RUN_AS_NODE=
set "RT=%LOCALAPPDATA%\BongBongChat\electron"
echo Dang chuan bi Electron...
robocopy "%~dp0node_modules\electron\dist" "%RT%" /E /NFL /NDL /NJH /NJS /NP >nul
echo Dang chay Bong Bong Chat... (dong cua so nay se tat app)
"%RT%\electron.exe" "%~dp0."
echo.
echo App da thoat, ma loi: %ERRORLEVEL%
echo Log: %APPDATA%\bong-bong-chat\app.log
pause
