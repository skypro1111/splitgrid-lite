@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0splitgrid-hook.ps1" %*
exit /b 0
