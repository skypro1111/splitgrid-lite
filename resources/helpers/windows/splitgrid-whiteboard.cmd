@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" whiteboard SPLITGRID_WHITEBOARD_ENDPOINT SPLITGRID_WHITEBOARD_TOKEN %*
exit /b 0
