@echo off
set ELECTRON_RUN_AS_NODE=
set "RT=%LOCALAPPDATA%\BongBongChat\electron"
rem Electron crash khi nam trong thu muc co dau cach -> chep sang thu muc khong dau cach
robocopy "%~dp0node_modules\electron\dist" "%RT%" /E /NFL /NDL /NJH /NJS /NP >nul
start "" "%RT%\electron.exe" "%~dp0."
