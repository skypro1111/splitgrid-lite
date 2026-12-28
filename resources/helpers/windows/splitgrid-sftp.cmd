@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0_splitgrid-rpc.ps1" sftp SPLITGRID_SFTP_ENDPOINT SPLITGRID_SFTP_TOKEN %*
exit /b 0
