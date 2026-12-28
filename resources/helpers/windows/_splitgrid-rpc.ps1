# Shared Windows RPC helper for SplitGrid agent CLIs (PowerShell).
# Invoked by splitgrid-*.cmd shims:
#   powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File _splitgrid-rpc.ps1 <kind> <endpoint_var> <token_var> [args...]
param(
    [Parameter(Mandatory = $true, Position = 0)][string]$Kind,
    [Parameter(Mandatory = $true, Position = 1)][string]$EndpointVar,
    [Parameter(Mandatory = $true, Position = 2)][string]$TokenVar,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest
)

$ErrorActionPreference = 'Stop'

$terminal = [Environment]::GetEnvironmentVariable('SPLITGRID_TERMINAL')
if ([string]::IsNullOrEmpty($terminal)) {
    Write-Output '{"ok":false,"error":"not_in_splitgrid"}'
    exit 0
}

$endpoint = [Environment]::GetEnvironmentVariable($EndpointVar)
if ([string]::IsNullOrEmpty($endpoint)) {
    $endpoint = "http://127.0.0.1:19558/$Kind"
}
$token = [Environment]::GetEnvironmentVariable($TokenVar)
if ($null -eq $token) { $token = '' }
$argv = @()
if ($null -ne $Rest) { $argv = @($Rest) }

$payloadObj = [ordered]@{
    kind     = $Kind
    terminal = $terminal
    token    = $token
    cwd      = (Get-Location).Path
    argv     = $argv
}
$json = $payloadObj | ConvertTo-Json -Compress -Depth 4
$bytes = [System.Text.Encoding]::UTF8.GetBytes($json)

try {
    $resp = Invoke-WebRequest -UseBasicParsing -Method Post -Uri $endpoint -ContentType 'application/json; charset=utf-8' -Body $bytes -TimeoutSec 35
    Write-Output $resp.Content
} catch {
    $msg = $_.Exception.Message -replace '"', '\"'
    Write-Output "{`"ok`":false,`"error`":`"request_failed`",`"message`":`"$msg`"}"
}
exit 0
