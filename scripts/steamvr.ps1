<#
.SYNOPSIS
Starts SteamVR on the host, ready for a headset that is connected through vrcu-link.

.DESCRIPTION
ALVR shows SteamVR in the headset. It normally expects the headset on the same network. This
script tells it to use 127.0.0.2 instead, where the host app forwards ALVR's ports (TCP 9943 and
9944) to the headset, wherever that is.

Prints one line of JSON: {"state":"ready"} or {"state":"failed","problem":"...","message":"..."}.
Problems: steam_missing, steamvr_missing, alvr_missing, alvr_no_answer, alvr_refused.

-ProtectAlvr is for the installer and needs administrator rights. ALVR's control page (TCP 8082)
has no password and answers the whole local network. The rule closes it for other computers.

Works with ALVR 20.14.x and Windows PowerShell 5.1 or later.
#>
[CmdletBinding()]
param(
    [switch]$ProtectAlvr,
    [switch]$RemoveProtection,
    [int]$TimeoutSeconds = 120
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$RuleName = 'VRCU: ALVR control page only from this computer'
$Alvr = 'http://127.0.0.1:8082/api'
$Headset = 'vrcu-headset'
$HeadsetAddress = '127.0.0.2'

function Write-Failure([string]$Problem, [string]$Message) {
    [ordered]@{ state = 'failed'; problem = $Problem; message = $Message } | ConvertTo-Json -Compress
}

function Find-Alvr {
    # ALVR registers its folder with SteamVR the first time it starts SteamVR.
    $paths = Join-Path $env:LOCALAPPDATA 'openvr\openvrpaths.vrpath'
    if (-not (Test-Path -LiteralPath $paths)) { return $null }
    $drivers = (Get-Content -LiteralPath $paths -Raw -Encoding UTF8 | ConvertFrom-Json).external_drivers
    foreach ($folder in @($drivers)) {
        if (-not $folder) { continue }
        $manifest = Join-Path $folder 'driver.vrdrivermanifest'
        if (-not (Test-Path -LiteralPath $manifest)) { continue }
        if ((Get-Content -LiteralPath $manifest -Raw | ConvertFrom-Json).name -eq 'alvr_server') { return $folder }
    }
}

function Test-Alvr {
    try {
        $null = Invoke-WebRequest "$Alvr/ping" -Headers @{ 'X-ALVR' = 'true' } -UseBasicParsing -TimeoutSec 2
        return $true
    }
    catch { return $false }
}

function Send-Alvr($Request) {
    $body = ConvertTo-Json $Request -Depth 10 -Compress
    $null = Invoke-WebRequest "$Alvr/dashboard-request" -Method Post -Headers @{ 'X-ALVR' = 'true' } `
        -ContentType 'application/json' -Body $body -UseBasicParsing -TimeoutSec 5
}

function Set-AlvrHeadset {
    # One TCP connection each for control and video. ALVR's UDP mode needs the same port number on
    # the headset for ALVR itself and for our forwarding, which cannot work.
    $path = 'session_settings', 'connection', 'stream_protocol', 'variant' | ForEach-Object { @{ Name = $_ } }
    Send-Alvr @{ SetValues = @(@{ path = @($path); value = 'Tcp' }) }
    $actions = @(
        @{ AddIfMissing = @{ trusted = $true; manual_ips = @($HeadsetAddress) } },
        @{ SetManualIps = @($HeadsetAddress) },
        'Trust'
    )
    foreach ($action in $actions) {
        Send-Alvr @{ UpdateClientList = @{ hostname = $Headset; action = $action } }
    }
}

if ($RemoveProtection) {
    Remove-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue
    return
}
if ($ProtectAlvr) {
    # A block rule wins over the rule that ALVR adds, which opens every port.
    Remove-NetFirewallRule -DisplayName $RuleName -ErrorAction SilentlyContinue
    $null = New-NetFirewallRule -DisplayName $RuleName -Direction Inbound -Action Block `
        -Protocol TCP -LocalPort 8082 -Profile Any
    return
}

if (-not (Test-Path -LiteralPath 'Registry::HKEY_CLASSES_ROOT\steam')) {
    return Write-Failure 'steam_missing' 'Steam is not installed on the host.'
}
if (-not (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'openvr\openvrpaths.vrpath'))) {
    return Write-Failure 'steamvr_missing' 'SteamVR is not installed, or has never been started on the host.'
}
$folder = Find-Alvr
if (-not $folder) {
    return Write-Failure 'alvr_missing' 'Start SteamVR once from the ALVR Dashboard on the host.'
}

if (-not (Test-Alvr)) {
    # The dashboard restarts SteamVR when ALVR needs it, for example at the first connection.
    $dashboard = Join-Path $folder 'ALVR Dashboard.exe'
    if ((Test-Path -LiteralPath $dashboard) -and -not (Get-Process 'ALVR Dashboard' -ErrorAction SilentlyContinue)) {
        Start-Process -FilePath $dashboard -WindowStyle Minimized
    }
    if (-not (Get-Process 'vrserver' -ErrorAction SilentlyContinue)) {
        Start-Process 'steam://rungameid/250820'
    }
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while (-not (Test-Alvr)) {
        if ((Get-Date) -gt $deadline) {
            return Write-Failure 'alvr_no_answer' 'SteamVR did not start with ALVR. Look at the host screen.'
        }
        Start-Sleep -Milliseconds 500
    }
}
try { Set-AlvrHeadset }
catch { return Write-Failure 'alvr_refused' "ALVR did not accept its settings: $($_.Exception.Message)" }
'{"state":"ready"}'
