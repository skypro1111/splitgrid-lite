@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" sql SPLITGRID_SQL_ENDPOINT SPLITGRID_SQL_TOKEN %*
exit /b 0
