@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" history SPLITGRID_HISTORY_ENDPOINT SPLITGRID_HISTORY_TOKEN %*
exit /b 0
