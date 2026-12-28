@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" agent SPLITGRID_AGENT_ENDPOINT SPLITGRID_AGENT_TOKEN %*
exit /b 0
