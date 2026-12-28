@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" terminal SPLITGRID_TERMINAL_ENDPOINT SPLITGRID_TERMINAL_TOKEN %*
exit /b 0
