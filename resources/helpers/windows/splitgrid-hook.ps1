# SplitGrid agent lifecycle hook (Windows PowerShell).
# Invoked as: splitgrid-hook.cmd <event>
# Always exits 0 and never stalls the calling agent.
param(
    [Parameter(Position = 0)][string]$EventName = ''
)

$ErrorActionPreference = 'SilentlyContinue'

$terminal = [Environment]::GetEnvironmentVariable('SPLITGRID_TERMINAL')
if ([string]::IsNullOrEmpty($terminal)) {
    exit 0
}

$endpoint = [Environment]::GetEnvironmentVariable('SPLITGRID_HOOK_ENDPOINT')
if ([string]::IsNullOrEmpty($endpoint)) {
    $endpoint = 'http://127.0.0.1:19558/hook'
}

$body = '{}'
try {
    if ([Console]::IsInputRedirected) {
        $raw = [Console]::In.ReadToEnd()
        if (-not [string]::IsNullOrWhiteSpace($raw)) {
            $body = $raw
        }
    }
} catch {}

$url = "$endpoint`?terminal=$([Uri]::EscapeDataString($terminal))&event=$([Uri]::EscapeDataString($EventName))"
try {
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($body)
    $null = Invoke-WebRequest -UseBasicParsing -Method Post -Uri $url -ContentType 'application/json; charset=utf-8' -Body $bytes -TimeoutSec 2
} catch {}
exit 0
