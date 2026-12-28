@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" browser SPLITGRID_BROWSER_ENDPOINT SPLITGRID_BROWSER_TOKEN %*
exit /b 0
