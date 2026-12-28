@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" plugin SPLITGRID_PLUGIN_ENDPOINT SPLITGRID_PLUGIN_TOKEN %*
exit /b 0
